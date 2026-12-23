//! The buttons under the main window's thumbnail and the progress on its
//! taskbar button. Both exist only as long as the main window.

use std::{cell::Cell, rc::Rc};

use async_channel::Sender;
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        UI::{
            Shell::{
                DefSubclassProc, ITaskbarList3, RemoveWindowSubclass, SetWindowSubclass,
                TBPF_NOPROGRESS, TBPF_NORMAL, TBPF_PAUSED, THB_FLAGS, THB_ICON, THB_TOOLTIP,
                THBF_DISABLED, THBF_ENABLED, THBN_CLICKED, THUMBBUTTON, TaskbarList,
            },
            WindowsAndMessaging::{RegisterWindowMessageW, WM_COMMAND, WM_NCDESTROY},
        },
    },
    core::{Result, w},
};

use super::{Event, icon::Icon, system::copy_text};

const SUBCLASS: usize = 0x6c70_0002;

/// The buttons, from left to right.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Does {
    Like,
    Back,
    Play,
    On,
    Lyrics,
}

impl Does {
    pub const ALL: [Self; 5] = [Self::Like, Self::Back, Self::Play, Self::On, Self::Lyrics];

    /// The command ID of the button in `WM_COMMAND`.
    fn id(self) -> u32 {
        0x100 + self as u32
    }
}

pub struct Button {
    pub does: Does,
    pub icon: Icon,
    pub tip: &'static str,
    pub enabled: bool,
}

pub struct Taskbar {
    state: Rc<State>,
}

struct State {
    hwnd: HWND,
    list: ITaskbarList3,
    /// Whether the window has a taskbar button. Calls before that have no
    /// effect.
    ready: Cell<bool>,
    created: u32,
    buttons: Cell<Vec<Button>>,
    progress: Cell<Option<(f32, bool)>>,
    clicks: Sender<Event>,
}

impl Taskbar {
    /// Button clicks are sent to `clicks`. Call this where gpui builds the root
    /// view, before the window is on the taskbar.
    pub fn new(hwnd: HWND, buttons: Vec<Button>, clicks: Sender<Event>) -> Result<Self> {
        unsafe {
            let list: ITaskbarList3 = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)?;
            list.HrInit()?;
            let state = Rc::new(State {
                hwnd,
                list,
                ready: Cell::new(false),
                created: RegisterWindowMessageW(w!("TaskbarButtonCreated")),
                buttons: Cell::new(buttons),
                progress: Cell::new(None),
                clicks,
            });
            // The subclass holds its own reference until the window is destroyed.
            let owned = Rc::into_raw(state.clone());
            if !SetWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS, owned as usize).as_bool() {
                drop(Rc::from_raw(owned));
                return Err(windows::core::Error::from_thread());
            }
            Ok(Self { state })
        }
    }

    fn is_ready(&self) -> bool {
        self.state.ready.get()
    }

    /// Updates icons, tooltips and states. The set of buttons has to stay the
    /// same as in [`Self::new`].
    pub fn set_buttons(&self, buttons: Vec<Button>) -> Result<()> {
        let shown = buttons_data(&buttons);
        self.state.buttons.set(buttons);
        if !self.is_ready() {
            return Ok(());
        }
        unsafe {
            self.state
                .list
                .ThumbBarUpdateButtons(self.state.hwnd, &shown)
        }
    }

    /// The progress from 0 to 1 and whether playback is paused. `None` removes
    /// the progress.
    pub fn set_progress(&self, progress: Option<(f32, bool)>) -> Result<()> {
        self.state.progress.set(progress);
        if self.is_ready() {
            self.state.show_progress()
        } else {
            Ok(())
        }
    }
}

impl State {
    fn show_progress(&self) -> Result<()> {
        unsafe {
            let Some((done, paused)) = self.progress.get() else {
                return self.list.SetProgressState(self.hwnd, TBPF_NOPROGRESS);
            };
            self.list
                .SetProgressValue(self.hwnd, (done * 1000.0) as u64, 1000)?;
            self.list
                .SetProgressState(self.hwnd, if paused { TBPF_PAUSED } else { TBPF_NORMAL })
        }
    }

    /// Called when the taskbar has created a button for the window: at startup
    /// and whenever Explorer has restarted.
    fn show_all(&self) -> Result<()> {
        self.ready.set(true);
        let buttons = self.buttons.take();
        let shown = buttons_data(&buttons);
        self.buttons.set(buttons);
        unsafe { self.list.ThumbBarAddButtons(self.hwnd, &shown)? };
        self.show_progress()
    }
}

fn buttons_data(buttons: &[Button]) -> Vec<THUMBBUTTON> {
    buttons
        .iter()
        .map(|button| {
            let mut data = THUMBBUTTON {
                dwMask: THB_ICON | THB_TOOLTIP | THB_FLAGS,
                iId: button.does.id(),
                hIcon: button.icon.handle(),
                dwFlags: if button.enabled {
                    THBF_ENABLED
                } else {
                    THBF_DISABLED
                },
                ..Default::default()
            };
            copy_text(&mut data.szTip, button.tip);
            data
        })
        .collect()
}

unsafe extern "system" fn subclass_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    state: usize,
) -> LRESULT {
    unsafe {
        let pointer = state as *const State;
        let state = &*pointer;
        let (low, high) = ((wparam.0 & 0xffff) as u32, (wparam.0 >> 16) as u32);
        if message == state.created {
            // The window works without the buttons.
            _ = state.show_all();
        } else if message == WM_COMMAND
            && high == THBN_CLICKED
            && let Some(button) = Does::ALL.into_iter().find(|does| does.id() == low)
        {
            _ = state.clicks.try_send(Event::Button(button));
            return LRESULT(0);
        } else if message == WM_NCDESTROY {
            _ = RemoveWindowSubclass(hwnd, Some(subclass_proc), id);
            drop(Rc::from_raw(pointer));
        }
        DefSubclassProc(hwnd, message, wparam, lparam)
    }
}
