//! How the user has arranged the sidebar, kept in the records of the account.

use gpui::{App, Context, Entity, SharedString, Task};
use lapis_model::{PlaylistId, UserId};
use lapis_store::{Layout, Pin, SidebarSection};
use lapis_ui::{IconName, MenuItem, Toast, toast};

use crate::services::services;

pub struct Arrangement {
    layout: Layout,
    /// Whose it is, once that has been read.
    owner: Option<Option<UserId>>,
    reading: Task<()>,
}

impl Arrangement {
    pub fn new() -> Self {
        Self {
            layout: Layout::default(),
            owner: None,
            reading: Task::ready(()),
        }
    }

    /// Reads that of whoever is signed in now, if it is not there yet.
    pub fn follow(&mut self, cx: &mut Context<Self>) {
        let engine = &services(cx).engine;
        let owner = Some(engine.account().map(|account| account.user.id));
        if self.owner == owner {
            return;
        }
        self.owner = owner;
        let layout = engine.profile().layout();
        self.reading = cx.spawn(async move |this, cx| {
            let layout = layout.await.unwrap_or_else(|error| {
                log::error!("how the sidebar is arranged cannot be read: {error}");
                Layout::default()
            });
            let _ = this.update(cx, |this, cx| {
                this.layout = layout;
                cx.notify();
            });
        });
    }

    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    pub fn is_pinned(&self, pin: Pin) -> bool {
        self.layout.pins.contains(&pin)
    }

    pub fn is_folded(&self, section: SidebarSection) -> bool {
        self.layout.folded.contains(&section)
    }

    /// Changes something and writes it down.
    pub fn change(&mut self, change: impl FnOnce(&mut Layout), cx: &mut Context<Self>) {
        let mut layout = self.layout.clone();
        change(&mut layout);
        if layout != self.layout {
            self.layout = layout;
            // It is written whether or not anybody waits.
            drop(services(cx).engine.profile().save_layout(&self.layout));
            cx.notify();
        }
    }

    /// The order of some of the playlists. The others keep theirs.
    pub fn order_playlists(&mut self, ids: Vec<PlaylistId>, cx: &mut Context<Self>) {
        self.change(
            |layout| {
                layout.playlists.retain(|id| !ids.contains(id));
                layout.playlists.extend(ids);
            },
            cx,
        );
    }
}

/// The item of a menu that does it. `name` is what it is called there.
pub fn pin_item(what: Pin, name: SharedString, cx: &App) -> MenuItem {
    let is_pinned = services(cx).arrangement.read(cx).is_pinned(what);
    let (icon, label) = if is_pinned {
        (IconName::PinOff, "从侧栏取消")
    } else {
        (IconName::Pin, "钉到侧栏")
    };
    let item = MenuItem::new(label).icon(icon);
    item.on_select(move |_, cx| pin(what, !is_pinned, name.clone(), cx))
}

/// Pins something to the sidebar or takes it off, and says so. `name` is what
/// it is called there.
pub fn pin(pin: Pin, on: bool, name: SharedString, cx: &mut App) {
    let arrangement: Entity<Arrangement> = services(cx).arrangement.clone();
    let before = arrangement.read(cx).layout.pins.clone();
    arrangement.update(cx, |this, cx| {
        this.change(
            |layout| {
                layout.pins.retain(|&other| other != pin);
                if on {
                    layout.pins.push(pin);
                }
            },
            cx,
        );
    });
    let said = if on {
        Toast::new(format!("已把「{name}」钉到侧栏")).icon(IconName::Pin)
    } else {
        Toast::new(format!("已从侧栏取消「{name}」")).icon(IconName::PinOff)
    };
    let undo = said.action("撤销", move |_, cx| {
        let pins = before.clone();
        arrangement.update(cx, |this, cx| {
            this.change(|layout| layout.pins = pins, cx);
        });
    });
    toast(cx, undo);
}
