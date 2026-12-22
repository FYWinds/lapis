//! Development mode of the lapis client. The app links this crate only with
//! its `devtools` feature; release builds contain none of it.
//!
//! - Experiment overrides and debug switches, in a window of their own
//!   (`Ctrl+Shift+D`).
//! - The pick tool (`Ctrl+Shift+C`): pick a region of the main window, write a
//!   comment, and send both to a coding agent through `lapis-dev-bridge`.
//! - The page and the window frame are remembered between runs, so a rebuild
//!   and restart comes back to the same place.

mod capture;
mod frame_log;
mod panel;
mod picker;
mod remote;
mod state;

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{
    AnyWindowHandle, App, BorderStyle, Bounds, Entity, Global, IntoElement, KeyBinding, Pixels,
    TitlebarOptions, Window, WindowBounds, WindowOptions, actions, canvas, div, outline, point,
    prelude::*, px, rems, size,
};
use gpui_base::Root;
use lapis_experiments::{Experiments, registry};
use lapis_ui::{
    ActiveExperiments, ActiveTheme, AppearanceMode, ColorScheme, ComponentFrame, IconName, NavItem,
};

pub use remote::Report;
pub use state::DevState;

actions!(lapis_dev, [TogglePicker, ToggleDevPanel]);

/// Debug switch: draw the bounds of every tagged component.
pub(crate) const FLAG_COMPONENT_OUTLINES: &str = "component-outlines";

/// Debug switch: measure the time between frames.
pub(crate) const FLAG_FRAME_LOG: &str = "frame-log";

/// Makes the choice of the option at an index.
type Choose = Rc<dyn Fn(usize, &mut App)>;

/// Something of the app the development panel can change. What was chosen is
/// remembered for the next run.
pub struct Choice {
    pub id: &'static str,
    pub title: &'static str,
    pub note: &'static str,
    /// Identifier and name of each.
    pub options: Vec<(&'static str, &'static str)>,
    pub current: Box<dyn Fn(&App) -> usize>,
    pub choose: Choose,
}

/// What the app tells the development tools about itself.
pub struct AppInfo {
    /// Name and version, as reported to the agent.
    pub app: String,
    /// Absolute path of the workspace; source locations are relative to it.
    pub source_root: String,
}

pub(crate) struct DevTools {
    pub(crate) info: AppInfo,
    pub(crate) dir: PathBuf,
    pub(crate) state: DevState,
    main_window: Option<AnyWindowHandle>,
    panel_window: Option<AnyWindowHandle>,
    /// Those besides the main one that a script can work.
    windows: Vec<(&'static str, AnyWindowHandle)>,
    pub(crate) picker: Option<Entity<picker::Picker>>,
    /// The pick tool's side panel is showing in the main window.
    pub(crate) picker_open: bool,
    pub(crate) choices: Vec<Choice>,
    frames: frame_log::FrameLog,
    /// How often the main window was drawn.
    drawn: u64,
    pub(crate) report: Option<Report>,
}

impl Global for DevTools {}

impl DevTools {
    pub(crate) fn save_state(&self) {
        if let Err(err) = self.state.save(&self.dir.join("state.json")) {
            eprintln!(
                "lapis dev: cannot save {}: {err}",
                self.dir.join("state.json").display()
            );
        }
    }
}

fn dir() -> PathBuf {
    std::env::var_os("LAPIS_DEV_DIR")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| lapis_dev_bridge::local_state_dir().map(|dir| dir.join("dev")))
        .unwrap_or_else(|| std::env::temp_dir().join("lapis-dev"))
}

/// What was chosen last for a [`Choice`], by its identifier. Also works before
/// [`init`], for what has to be known earlier.
pub fn saved_choice(id: &str) -> Option<String> {
    let mut state = DevState::load(&dir().join("state.json"));
    state.choices.remove(id)
}

/// Call once, after `lapis_ui::init` and before opening a window. Installs the
/// experiments with the local overrides applied.
pub fn init(cx: &mut App, info: AppInfo) {
    let dir = dir();
    cx.set_global(ActiveExperiments(load_experiments(
        &dir.join("experiments.json"),
    )));
    cx.set_global(DevTools {
        info,
        state: DevState::load(&dir.join("state.json")),
        dir,
        main_window: None,
        panel_window: None,
        windows: Vec::new(),
        picker: None,
        picker_open: false,
        choices: Vec::new(),
        frames: frame_log::FrameLog::default(),
        drawn: 0,
        report: None,
    });

    cx.bind_keys([
        KeyBinding::new("ctrl-shift-c", TogglePicker, None),
        KeyBinding::new("ctrl-shift-d", ToggleDevPanel, None),
    ]);
    cx.on_action(|_: &TogglePicker, cx| toggle_picker(cx));
    cx.on_action(|_: &ToggleDevPanel, cx| toggle_panel(cx));
    picker::init(cx);

    let state = &cx.global::<DevTools>().state;
    let scheme = state.scheme.as_deref().and_then(ColorScheme::from_id);
    let mode = state
        .appearance
        .as_deref()
        .and_then(AppearanceMode::from_id);
    if let Some(scheme) = scheme {
        lapis_ui::set_color_scheme(cx, scheme);
    }
    if let Some(mode) = mode {
        lapis_ui::set_appearance_mode(cx, mode);
    }
}

fn load_experiments(path: &std::path::Path) -> Experiments {
    match Experiments::load(registry::ALL, path) {
        Ok((experiments, dropped)) => {
            for entry in dropped {
                eprintln!(
                    "lapis dev: ignoring an override in {}: {entry}",
                    path.display()
                );
            }
            experiments
        }
        Err(err) => {
            // Keep the unreadable file for inspection and start without overrides.
            let aside = path.with_extension("json.unreadable");
            eprintln!(
                "lapis dev: cannot read {} ({err}); moving it to {}",
                path.display(),
                aside.display()
            );
            let _ = std::fs::rename(path, aside);
            Experiments::load(registry::ALL, path).map_or_else(
                |_| Experiments::new(registry::ALL),
                |(experiments, _)| experiments,
            )
        }
    }
}

/// Switches the colour scheme and remembers it for the next run.
pub fn set_color_scheme(cx: &mut App, scheme: ColorScheme) {
    lapis_ui::set_color_scheme(cx, scheme);
    let dev = cx.global_mut::<DevTools>();
    dev.state.scheme = Some(scheme.id.to_owned());
    dev.save_state();
}

/// Switches between light, dark and following the system, and remembers it
/// for the next run.
pub fn set_appearance_mode(cx: &mut App, mode: AppearanceMode) {
    lapis_ui::set_appearance_mode(cx, mode);
    let dev = cx.global_mut::<DevTools>();
    dev.state.appearance = Some(mode.id().to_owned());
    dev.save_state();
}

/// Adds a choice to the development panel, and makes it as it was made in the
/// last run.
pub fn offer(cx: &mut App, choice: Choice) {
    let dev = cx.global_mut::<DevTools>();
    let saved = dev.state.choices.get(choice.id).and_then(|saved| {
        let is = |option: &(&str, &str)| option.0 == saved;
        choice.options.iter().position(is)
    });
    let choose = choice.choose.clone();
    dev.choices.push(choice);
    if let Some(index) = saved {
        choose(index, cx);
    }
}

pub(crate) fn choose(cx: &mut App, choice: usize, option: usize) {
    let dev = cx.global_mut::<DevTools>();
    let Some(offered) = dev.choices.get(choice) else {
        return;
    };
    let id = offered.options[option].0;
    let choose = offered.choose.clone();
    dev.state.choices.insert(offered.id.into(), id.into());
    dev.save_state();
    choose(option, cx);
    cx.refresh_windows();
}

/// Has the app say something about itself to a script that asks for it, such as
/// how far a page is scrolled.
pub fn set_report(cx: &mut App, report: Report) {
    cx.global_mut::<DevTools>().report = Some(report);
}

/// The page that was open when the last run ended.
pub fn saved_route(cx: &App) -> Option<String> {
    cx.global::<DevTools>().state.route.clone()
}

/// The frame the main window had when the last run ended.
pub fn saved_window_bounds(cx: &App) -> Option<WindowBounds> {
    let state = &cx.global::<DevTools>().state;
    let [x, y, width, height] = state.window?;
    let bounds = Bounds::new(point(px(x), px(y)), size(px(width), px(height)));
    Some(if state.maximized {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    })
}

/// Remembers the page the app is showing.
pub fn set_route(cx: &mut App, route: &str) {
    let dev = cx.global_mut::<DevTools>();
    dev.state.route = Some(route.to_owned());
    dev.save_state();
}

/// Call while building the main window.
pub fn attach_main_window(window: &mut Window, cx: &mut App) {
    cx.global_mut::<DevTools>().main_window = Some(window.window_handle());
    remote::listen(window.window_handle(), cx);
}

/// Lets a script find another window by this name. Call while building it.
pub fn name_window(name: &'static str, window: &Window, cx: &mut App) {
    let windows = &mut cx.global_mut::<DevTools>().windows;
    windows.retain(|(own, _)| *own != name);
    windows.push((name, window.window_handle()));
}

/// Remembers the frame of the main window. Call when that closes.
pub fn keep_frame(window: &Window, cx: &mut App) {
    let (bounds, maximized) = match window.window_bounds() {
        WindowBounds::Windowed(bounds) | WindowBounds::Fullscreen(bounds) => (bounds, false),
        WindowBounds::Maximized(bounds) => (bounds, true),
    };
    let dev = cx.global_mut::<DevTools>();
    // The window was widened to make room for the pick tool's panel.
    let panel = if dev.picker_open && !maximized {
        picker_width(window)
    } else {
        px(0.)
    };
    dev.state.window = Some([
        bounds.origin.x.as_f32(),
        bounds.origin.y.as_f32(),
        (bounds.size.width - panel).as_f32(),
        bounds.size.height.as_f32(),
    ]);
    dev.state.maximized = maximized;
    dev.save_state();
}

/// Whether nothing may come to the front: a tool looks at the windows while
/// the user works on.
pub fn is_in_background() -> bool {
    std::env::var_os("LAPIS_DEV_BACKGROUND").is_some()
}

thread_local! {
    pub(crate) static CURSOR: Cell<Option<(i32, i32)>> = const { Cell::new(None) };
}

/// Where a script says that the pointer is on the desktop, for windows that
/// look for it there. To be asked on the main thread.
pub fn cursor() -> Option<(i32, i32)> {
    CURSOR.get()
}

/// Adapts the options of the main window to the debug switches. With
/// `LAPIS_DEV_BACKGROUND` set it opens behind the window in use, for a tool
/// that looks at it while the user works on.
pub fn window_options(mut options: WindowOptions, cx: &App) -> WindowOptions {
    if is_in_background() {
        options.focus = false;
    }
    if cx.global::<DevTools>().state.flag(FLAG_FRAME_LOG) || remote::dir().is_some() {
        // Otherwise a window in the background only gets thirty a second.
        options.inactive_frame_interval = None;
    }
    options
}

/// Whether something looks at the components of the whole window: a view that
/// is not drawn again does not report the ones in it.
pub fn watches_components(cx: &App) -> bool {
    let dev = cx.global::<DevTools>();
    dev.picker_open || dev.state.flag(FLAG_COMPONENT_OUTLINES)
}

/// Call at the start of the render of a window's root view.
pub fn begin_frame(window: &Window, cx: &mut App) {
    ComponentFrame::begin(window, cx);
    let dev = cx.global_mut::<DevTools>();
    if dev.main_window != Some(window.window_handle()) {
        return;
    }
    dev.drawn += 1;
    if dev.state.flag(FLAG_FRAME_LOG) {
        dev.frames.frame();
    }
}

/// How often the main window was drawn so far.
pub fn drawn(cx: &App) -> u64 {
    cx.global::<DevTools>().drawn
}

/// What the development tools draw over the main window, if anything.
pub fn overlay(cx: &App) -> Option<impl IntoElement + use<>> {
    if !cx.global::<DevTools>().state.flag(FLAG_COMPONENT_OUTLINES) {
        return None;
    }
    let color = cx.theme().accent;
    let outlines = canvas(
        |_, _, _| (),
        move |_, _, window, cx| {
            let Some(frame) = cx.try_global::<ComponentFrame>() else {
                return;
            };
            for component in frame.components(window.window_handle().window_id()) {
                window.paint_quad(outline(component.bounds, color, BorderStyle::Solid));
            }
        },
    );
    Some(outlines.absolute().top_0().left_0().size_full())
}

/// The entry points of the development tools, for the app's sidebar.
/// `low` for a window with little height, where they are a row of icons.
pub fn sidebar_controls(low: bool, cx: &App) -> impl IntoElement + use<> {
    div()
        .flex()
        .when(!low, |controls| controls.flex_col())
        .children(
            [
                NavItem::new("dev-pick", IconName::MousePointerClick, "选取反馈")
                    .selected(cx.global::<DevTools>().picker_open)
                    .on_click(|_, _, cx| toggle_picker(cx)),
                NavItem::new("dev-panel", IconName::Flask, "开发面板")
                    .on_click(|_, _, cx| toggle_panel(cx)),
            ]
            .map(|item| {
                div()
                    .when(low, |tool| tool.w(px(34.)))
                    .child(item.low(low).bare(low))
            }),
        )
}

/// gpui gives its inspector panel this much of the window's right side.
pub(crate) fn picker_width(window: &Window) -> Pixels {
    rems(30.).to_pixels(window.rem_size())
}

/// Opens or closes the pick tool in the main window.
pub(crate) fn toggle_picker(cx: &mut App) {
    let Some(main_window) = cx.global::<DevTools>().main_window else {
        return;
    };
    cx.defer(move |cx| {
        let _ = main_window.update(cx, |_, window, cx| {
            let opening = !cx.global::<DevTools>().picker_open;
            window.toggle_inspector(cx);
            cx.global_mut::<DevTools>().picker_open = opening;
            // The panel takes its width out of the content. Widen the window
            // by as much, so the UI under inspection keeps its layout.
            if !window.is_maximized() {
                let mut viewport = window.viewport_size();
                let panel = picker_width(window);
                viewport.width = if opening {
                    viewport.width + panel
                } else {
                    (viewport.width - panel).max(px(480.))
                };
                window.resize(viewport);
            }
        });
    });
}

/// Opens or closes the development panel window.
pub(crate) fn toggle_panel(cx: &mut App) {
    if let Some(panel_window) = cx.global_mut::<DevTools>().panel_window.take()
        && panel_window
            .update(cx, |_, window, _| window.remove_window())
            .is_ok()
    {
        return;
    }
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(460.), px(700.)), cx)),
        titlebar: Some(TitlebarOptions {
            title: Some("lapis 开发面板".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let opening = cx.open_window(options, |window, cx| {
        let panel = cx.new(|_| panel::DevPanel);
        cx.new(|cx| Root::new(panel, window, cx))
    });
    cx.spawn(async move |cx| match opening.await {
        Ok(handle) => {
            cx.update(|cx| cx.global_mut::<DevTools>().panel_window = Some(handle.into()))
        }
        Err(err) => eprintln!("lapis dev: cannot open the development panel: {err}"),
    })
    .detach();
}
