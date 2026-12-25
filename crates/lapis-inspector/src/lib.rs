//! The debug panel at the right side of the main window. It shows the element
//! under the mouse with its place in the source code, all elements as a tree,
//! and how long frames take. Styles can be edited while the program runs.
//!
//! It is the panel of gpui's inspector, which picks and highlights elements.
//! Development builds add a page of their own with [`extend`].

mod element_page;
mod frames_page;
mod panel;
mod selection;
mod style;
mod text;
mod tree_page;

use gpui::{
    AnyElement, AnyView, AnyWindowHandle, App, AppContext as _, Context, Empty, Entity, Global,
    Inspector, IntoElement, KeyBinding, Pixels, SharedString, Window, actions, px,
};

pub use selection::{Drawn, Selection};

use panel::Panel;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Element,
    Tree,
    Frames,
    /// The page of the [`Extension`].
    Extension,
}

/// What another crate adds to the panel.
pub struct Extension {
    /// The title of its page.
    pub title: SharedString,
    /// Creates its page when the panel is first opened.
    pub page: fn(&mut Window, &mut App) -> AnyView,
    /// Called after the user has picked an element on its page.
    pub on_pick: fn(&mut Window, &mut App),
    /// Finds the components around the selected element.
    pub components: fn(&Selection, &Window, &App) -> Vec<Component>,
}

/// A component that contains the selected element.
pub struct Component {
    pub name: SharedString,
    pub place: SharedString,
}

actions!(lapis_inspector, [Toggle]);

struct State {
    window: AnyWindowHandle,
    on_toggle: fn(&mut Window, &mut App),
    environment: fn(&Window) -> String,
    is_enabled: bool,
    page: Page,
    selection: Option<Selection>,
    is_picking: bool,
    /// Created when the panel is first opened, and kept to restore its state.
    panel: Option<Entity<Panel>>,
    extension: Option<Extension>,
}

impl Global for State {}

/// Call once, while building the window that the panel belongs to. The panel
/// does not open until [`set_enabled`] is called. `on_toggle` is called whenever
/// it was opened or closed. `environment` describes the system in the report
/// that can be copied from the panel.
pub fn init(
    on_toggle: fn(&mut Window, &mut App),
    environment: fn(&Window) -> String,
    window: &Window,
    cx: &mut App,
) {
    cx.set_global(State {
        window: window.window_handle(),
        on_toggle,
        environment,
        is_enabled: false,
        page: Page::default(),
        selection: None,
        is_picking: false,
        panel: None,
        extension: None,
    });
    cx.bind_keys([KeyBinding::new("ctrl-shift-i", Toggle, None)]);
    cx.on_action(|_: &Toggle, cx| toggle(cx));
    cx.set_inspector_renderer(Box::new(render));
    cx.register_inspector_element(|_, _| {
        |id, state: &_, _: &mut Window, cx: &mut App| {
            if let Some(selection) = &mut cx.global_mut::<State>().selection {
                selection.draw(&id, state);
            }
            Empty
        }
    });
}

/// Enables or disables the shortcuts of the panel. Disabling them closes it.
pub fn set_enabled(enabled: bool, cx: &mut App) {
    let state = cx.global_mut::<State>();
    let was_enabled = std::mem::replace(&mut state.is_enabled, enabled);
    if was_enabled && !enabled {
        update_window(cx, |window, cx| {
            if is_open(window) {
                close(window, cx);
            }
        });
    }
}

/// Call before [`set_enabled`].
pub fn extend(extension: Extension, cx: &mut App) {
    let state = cx.global_mut::<State>();
    debug_assert!(!state.is_enabled);
    state.extension = Some(extension);
}

/// The selected element, or the one under the mouse while picking.
pub fn selection(cx: &App) -> Option<&Selection> {
    cx.global::<State>().selection.as_ref()
}

/// Whether the mouse selects elements instead of operating the window.
pub fn is_picking(cx: &App) -> bool {
    cx.global::<State>().is_picking
}

/// Whether the panel is open on the page of the [`Extension`].
pub fn shows_extension(window: &Window, cx: &App) -> bool {
    is_open(window) && cx.global::<State>().page == Page::Extension
}

/// Whether the panel is open on a page that shows the components around the
/// selected element.
pub fn shows_components(window: &Window, cx: &App) -> bool {
    is_open(window) && matches!(cx.global::<State>().page, Page::Element | Page::Extension)
}

pub fn is_open(window: &Window) -> bool {
    window.inspector().is_some()
}

/// The width that the panel takes from the content of the window.
pub fn width(window: &Window) -> Pixels {
    if is_open(window) {
        window.inspector_width()
    } else {
        px(0.)
    }
}

/// Opens the panel on the page shown last, or closes it.
fn toggle(cx: &mut App) {
    if_usable(cx, |window, cx| {
        if is_open(window) {
            close(window, cx);
        } else {
            open(cx.global::<State>().page, window, cx);
        }
    });
}

/// Opens the page of the [`Extension`] and starts picking an element, or closes
/// the panel if it shows this page.
pub fn toggle_extension(cx: &mut App) {
    if_usable(cx, |window, cx| {
        if shows_extension(window, cx) {
            close(window, cx);
        } else {
            open(Page::Extension, window, cx);
            pick(true, window, cx);
        }
    });
}

/// Updates the window if the panel is enabled and the user can see it.
fn if_usable(cx: &mut App, update: fn(&mut Window, &mut App)) {
    if cx.global::<State>().is_enabled {
        update_window(cx, move |window, cx| {
            // The shortcuts also work in other windows while this one is minimized.
            if window.is_visible() {
                update(window, cx);
            }
        });
    }
}

/// Starts or stops selecting elements with the mouse.
pub fn pick(picking: bool, window: &mut Window, cx: &mut App) {
    let Some(inspector) = window.inspector() else {
        return;
    };
    inspector.update(cx, |inspector, _| {
        if picking {
            inspector.start_picking();
        } else {
            inspector.stop_picking();
        }
    });
    window.refresh();
}

/// Defers the update, because actions run while the window is already borrowed.
fn update_window(cx: &mut App, update: impl FnOnce(&mut Window, &mut App) + 'static) {
    let window = cx.global::<State>().window;
    cx.defer(move |cx| {
        // Fails if the window was closed in the meantime.
        let _ = window.update(cx, |_, window, cx| update(window, cx));
    });
}

/// Shows a page, and opens the panel if necessary.
fn open(page: Page, window: &mut Window, cx: &mut App) {
    if !is_open(window) {
        window.toggle_inspector(cx);
        pick(false, window, cx);
        (cx.global::<State>().on_toggle)(window, cx);
    }
    cx.global_mut::<State>().page = page;
    panel(window, cx).update(cx, |panel, cx| panel.show(Some(page), window, cx));
}

fn close(window: &mut Window, cx: &mut App) {
    panel(window, cx).update(cx, |panel, cx| panel.show(None, window, cx));
    window.toggle_inspector(cx);
    let state = cx.global_mut::<State>();
    state.selection = None;
    state.is_picking = false;
    (state.on_toggle)(window, cx);
}

fn panel(window: &mut Window, cx: &mut App) -> Entity<Panel> {
    if let Some(panel) = &cx.global::<State>().panel {
        return panel.clone();
    }
    let panel = cx.new(|cx| Panel::new(window, cx));
    cx.global_mut::<State>().panel = Some(panel.clone());
    panel
}

/// Called by gpui to draw the panel.
fn render(
    inspector: &mut Inspector,
    window: &mut Window,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    let state = cx.global_mut::<State>();
    let active = inspector.active_element_id();
    if state.selection.as_ref().map(|selection| &selection.id) != active {
        state.selection = active.cloned().map(Selection::new);
    }
    let was_picking = std::mem::replace(&mut state.is_picking, inspector.is_picking());
    let has_picked = was_picking && !state.is_picking && state.selection.is_some();
    let extension = state.extension.as_ref().map(|extension| extension.on_pick);
    if let Some(on_pick) = extension.filter(|_| has_picked && state.page == Page::Extension) {
        window.defer(cx, on_pick);
    }
    // Calls the function registered in `init`, which has nothing to show.
    drop(inspector.render_inspector_states(window, cx));
    panel(window, cx).into_any_element()
}

#[cfg(test)]
pub(crate) mod tests {
    use gpui::{ParentElement as _, Render, Styled as _, TestAppContext, WindowHandle, div};

    use super::*;

    pub struct Content;

    impl Render for Content {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size(px(10.)).child(div().child(div()))
        }
    }

    pub fn open_window(cx: &mut TestAppContext) -> WindowHandle<Content> {
        cx.update(|cx| lapis_ui::init(cx, lapis_ui::Looks::default()));
        cx.add_window(|window, cx| {
            init(|_, _| {}, |_| String::new(), window, cx);
            Content
        })
    }

    /// Updates the window and draws what has changed.
    pub fn step<R>(
        window: WindowHandle<Content>,
        cx: &mut TestAppContext,
        update: impl FnOnce(&mut Window, &mut App) -> R,
    ) -> R {
        let result = window.update(cx, |_, window, cx| update(window, cx));
        cx.run_until_parked();
        result.expect("an open window")
    }

    #[gpui::test]
    fn the_panel_only_opens_while_it_is_enabled(cx: &mut TestAppContext) {
        let window = open_window(cx);
        let after = |change: fn(&mut App), cx: &mut TestAppContext| {
            step(window, cx, |_, cx| change(cx));
            step(window, cx, |window, _| is_open(window))
        };
        assert!(!after(toggle, cx));
        assert!(!after(|cx| set_enabled(true, cx), cx));
        assert!(after(toggle, cx));
        assert!(!after(|cx| set_enabled(false, cx), cx));
        assert!(!after(toggle, cx));
    }
}
