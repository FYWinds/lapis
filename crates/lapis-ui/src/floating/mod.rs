//! Floating elements drawn above everything else: menus, panels attached to a
//! button, and tooltips.
//!
//! Only one menu or panel is open at a time in the whole application. It is
//! stored in a global instead of the element that opened it, so it stays open
//! when its row is rebuilt or scrolled out of a virtual list, and can still be
//! drawn during its closing animation. [`FloatLayer`] draws it.
//!
//! A float grows out of the element that opened it. It is centered on that
//! element and only shifted to stay inside the window. It scales from the point
//! on its edge that faces the element.

mod layer;
mod place;
mod tip;
mod trigger;

use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, AnyWindowHandle, App, Bounds, Div, ElementId, EntityId, FocusHandle, Global,
    GlobalElementId, InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, Pixels,
    Point, Subscription, Window, WindowId,
};
use gpui_base::{DeferredPopover, Easing, GlobalState};

use crate::menu::{Menu, MenuItem, MenuState, Outcome};
use crate::{Glass, motion};

pub use layer::FloatLayer;
pub(crate) use layer::OpenSubmenu;
pub(crate) use place::{Anchoring, Side};
pub use place::{FloatRegion, FloatRoom};
pub use tip::{TipAnchor, hide_tip, point_tip};
pub(crate) use tip::{correct_tip, flash_tip, hover_tip, scrolled};
pub(crate) use trigger::{
    ClickHandler, Opens, context_over, context_target, measured, measured_with_tip, opening,
};

/// Initial scale of a panel when it opens.
const SEED: f32 = 0.55;
const GROW: Duration = Duration::from_millis(300);
const FADE: Duration = Duration::from_millis(180);
const LEAVE: Duration = Duration::from_millis(200);

pub(crate) type Handler = Rc<dyn Fn(&mut Window, &mut App)>;
type MenuBuilder = Rc<dyn Fn(&mut Window, &mut App) -> Menu>;
/// Builds an item for the menu of whatever is around an element.
pub type ItemBuilder = Rc<dyn Fn(&mut Window, &mut App) -> MenuItem>;
pub(crate) type PanelBuilder = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

/// What is inside the open panel.
enum Body {
    Menu {
        state: Box<MenuState>,
        /// Rebuilds the menu after an item that keeps it open.
        build: MenuBuilder,
    },
    Panel {
        build: PanelBuilder,
        glass: Glass,
    },
}

/// What opened a float.
enum Owner {
    /// An element, identified by its path, since ids are not unique.
    Element(GlobalElementId),
    /// Something without an element, or acting on behalf of one.
    Named(ElementId),
}

struct Float {
    window: AnyWindowHandle,
    owner: Owner,
    anchoring: Anchoring,
    /// The mouse button that opened it from its trigger and closes it there
    /// again. Any other press outside closes the float immediately.
    toggles: Option<MouseButton>,
    body: Body,
    focus: FocusHandle,
    /// The previously focused element, which gets the focus back on close.
    restore: Option<FocusHandle>,
    opened: Instant,
    /// Whether the window was active when the float opened.
    in_use: bool,
    /// Unique number, used in the ids of its elements.
    generation: usize,
    /// Tells popups of gpui-base that another popup was opened after them.
    _popup: DeferredPopover,
}

/// A closing float: still drawn, but no longer interactive.
struct Leaving {
    float: Float,
    since: Instant,
    /// Its opacity and scale when it was closed.
    size: (f32, f32),
}

/// The floats of one window.
#[derive(Default)]
struct Floats {
    open: Option<Float>,
    leaving: Option<Leaving>,
    tip: Option<tip::Tip>,
    tips: usize,
    /// The element with a tooltip last drawn under the pointer, and its bounds.
    under: Option<(GlobalElementId, Bounds<Pixels>)>,
    /// The item offered by the text under the current right press.
    offered: Option<ItemBuilder>,
    /// The view the layer was last drawn in, so that only that view is redrawn.
    view: Option<EntityId>,
}

#[derive(Default)]
struct Host {
    windows: HashMap<WindowId, Floats>,
    generation: usize,
}

impl Global for Host {}

impl Floats {
    fn open(&self) -> Option<&Float> {
        self.open.as_ref()
    }

    fn leaving(&self) -> Option<&Float> {
        self.leaving.as_ref().map(|leaving| &leaving.float)
    }
}

/// Call once at startup, before any float is opened.
pub(crate) fn init(cx: &mut App) {
    cx.set_global(Host::default());
    cx.on_window_closed(|cx, window| {
        cx.global_mut::<Host>().windows.remove(&window);
    })
    .detach();
}

fn floats<'a>(window: &Window, cx: &'a mut App) -> &'a mut Floats {
    let id = window.window_handle().window_id();
    cx.global_mut::<Host>().windows.entry(id).or_default()
}

fn shown_in<'a>(window: &Window, cx: &'a App) -> Option<&'a Floats> {
    let id = window.window_handle().window_id();
    cx.global::<Host>().windows.get(&id)
}

fn open_in<'a>(window: &Window, cx: &'a App) -> Option<&'a Float> {
    shown_in(window, cx)?.open.as_ref()
}

impl Owner {
    fn is_named(&self, id: &ElementId) -> bool {
        matches!(self, Self::Named(name) if name == id)
    }
}

/// Whether the float of element `id` is open. Call while drawing that element
/// or an ancestor, so that the same id elsewhere is not mistaken for it.
pub fn is_open(id: &ElementId, window: &mut Window, cx: &App) -> bool {
    let Some(open) = open_in(window, cx) else {
        return false;
    };
    match &open.owner {
        Owner::Named(name) => name == id,
        Owner::Element(path) if path.last() == Some(id) => window
            .with_global_id(id.clone(), |here, _| {
                path.starts_with(&here[..here.len() - 1])
            }),
        Owner::Element(_) => false,
    }
}

pub fn is_anything_open(window: &Window, cx: &App) -> bool {
    open_in(window, cx).is_some()
}

/// Redraws only the layer. Cached views are not redrawn.
fn redraw(window: &mut Window, cx: &mut App) {
    match floats(window, cx).view {
        Some(view) => cx.notify(view),
        None => window.refresh(),
    }
}

/// Opens a float and returns its focus handle, which is not focused yet.
fn open(
    owner: Owner,
    anchoring: Anchoring,
    toggles: Option<MouseButton>,
    body: Body,
    window: &mut Window,
    cx: &mut App,
) -> FocusHandle {
    let this = window.window_handle();
    let elsewhere = (cx.global::<Host>().windows.values())
        .filter_map(|floats| floats.open.as_ref())
        .map(|open| open.window)
        .find(|window| *window != this);
    if let Some(other) = elsewhere {
        // Fails if that window was just closed, which also closed its float.
        let _ = other.update(cx, |_, window, cx| close(window, cx));
    }
    close(window, cx);
    hide_tip(window, cx);
    let focus = cx.focus_handle();
    let restore = window.focused(cx);
    let popup = GlobalState::register_deferred_popover(cx);
    let host = cx.global_mut::<Host>();
    host.generation += 1;
    let generation = host.generation;
    floats(window, cx).open = Some(Float {
        window: this,
        owner,
        anchoring,
        toggles,
        body,
        focus: focus.clone(),
        restore,
        opened: Instant::now(),
        in_use: window.is_window_active(),
        generation,
        _popup: popup,
    });
    // The trigger is drawn as pressed and can be in any view.
    window.refresh();
    focus
}

fn menu_body(build: MenuBuilder, from_keyboard: bool, window: &mut Window, cx: &mut App) -> Body {
    let menu = build(window, cx);
    Body::Menu {
        state: Box::new(MenuState::new(menu, from_keyboard)),
        build,
    }
}

/// Adds `item` to the context menu that a right press on `child` opens. If
/// nothing around `child` has one, the press opens a menu with just this item.
pub fn offering(child: Div, item: ItemBuilder) -> Div {
    child.on_mouse_down(
        MouseButton::Right,
        move |event: &MouseDownEvent, window, cx| {
            offer(item.clone(), event.position, window, cx);
        },
    )
}

/// Offers `item` to the context menu around the text that was pressed, which
/// receives the same press afterwards.
pub(crate) fn offer(item: ItemBuilder, at: Point<Pixels>, window: &mut Window, cx: &mut App) {
    floats(window, cx).offered = Some(item);
    // Runs after the press has been handled.
    window.defer(cx, move |window, cx| {
        if floats(window, cx).offered.is_none() {
            return;
        }
        let menu = with_offered(Rc::new(|_, _| Menu::new()), window, cx);
        let body = menu_body(menu, false, window, cx);
        let owner = Owner::Named("offered".into());
        open(owner, Anchoring::Pointer(at), None, body, window, cx).focus(window, cx);
    });
}

/// Adds the item offered by the current press to a menu.
pub(crate) fn with_offered(build: MenuBuilder, window: &Window, cx: &mut App) -> MenuBuilder {
    match floats(window, cx).offered.take() {
        Some(item) => Rc::new(move |window, cx| {
            let item = item(window, cx);
            build(window, cx).offered(item)
        }),
        None => build,
    }
}

/// Opens a menu that was not triggered from an element, such as one for the row
/// selected with the keyboard. It opens below `at` with the first item
/// selected. `id` is the id of the element it acts on behalf of.
pub fn open_menu(
    id: impl Into<ElementId>,
    at: Bounds<Pixels>,
    menu: impl Fn(&mut Window, &mut App) -> Menu + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let body = menu_body(Rc::new(menu), true, window, cx);
    let anchoring = Anchoring::Pointer(at.bottom_left());
    open(Owner::Named(id.into()), anchoring, None, body, window, cx).focus(window, cx);
}

/// Opens a panel below a text field. The field keeps the focus and all key
/// events, and pressing it leaves the panel open. `content` must keep mouse
/// presses from moving the focus.
pub fn open_suggestions<E: IntoElement>(
    id: &ElementId,
    field: Bounds<Pixels>,
    glass: Glass,
    content: impl Fn(&mut Window, &mut App) -> E + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let body = Body::Panel {
        build: Rc::new(move |window, cx| content(window, cx).into_any_element()),
        glass,
    };
    let anchoring = Anchoring::beside(field, &Side::default());
    let toggles = Some(MouseButton::Left);
    open(
        Owner::Named(id.clone()),
        anchoring,
        toggles,
        body,
        window,
        cx,
    );
}

/// Whether the panel that [`open_suggestions`] opened for `id` is open.
pub fn has_suggestions(id: &ElementId, window: &Window, cx: &App) -> bool {
    open_in(window, cx).is_some_and(|open| open.owner.is_named(id))
}

/// Calls `left` when the user switches to another window while the suggestions
/// are open. An inactive window can be told again that it is inactive, or be
/// activated briefly because another one closed. Neither counts as switching.
pub fn on_suggestions_left<T: 'static>(
    id: ElementId,
    window: &mut Window,
    cx: &mut gpui::Context<T>,
    left: impl Fn(&mut T, &mut Window, &mut gpui::Context<T>) + 'static,
) -> Subscription {
    cx.observe_window_activation(window, move |this, window, cx| {
        let open = open_in(window, cx);
        let was_used = open.is_some_and(|open| open.owner.is_named(&id) && open.in_use);
        if was_used && !window.is_window_active() {
            left(this, window, cx);
        }
    })
}

/// Closes the open menu or panel of this window.
pub fn close(window: &mut Window, cx: &mut App) {
    let Some(open) = floats(window, cx).open.take() else {
        return;
    };
    if open.focus.contains_focused(window, cx) {
        match &open.restore {
            Some(previous) => previous.focus(window, cx),
            None => window.blur(cx),
        }
    }
    let size = growth(motion::elapsed(open.opened, Instant::now()));
    floats(window, cx).leaving = Some(Leaving {
        float: open,
        since: Instant::now(),
        size,
    });
    window.refresh();
}

/// Opacity and scale of a panel after `elapsed` time.
fn growth(elapsed: Duration) -> (f32, f32) {
    grown(SEED, elapsed)
}

fn grown(seed: f32, elapsed: Duration) -> (f32, f32) {
    let at = |length: Duration, easing: Easing| {
        easing.sample((elapsed.as_secs_f32() / length.as_secs_f32()).min(1.))
    };
    (
        at(FADE, Easing::EaseOut),
        seed + (1. - seed) * at(GROW, motion::EMPHASIZED_OUT),
    )
}

/// Opacity and scale of a panel that is not a float but opens like one.
pub fn growing(opened: Instant, window: &mut Window) -> (f32, f32) {
    let elapsed = motion::elapsed(opened, Instant::now());
    if elapsed < GROW {
        window.request_animation_frame();
    }
    growth(elapsed)
}

/// The same for a panel that was open from `opened` until `closed`. `None` once
/// it is gone.
pub fn shrinking(
    opened: Instant,
    closed: Instant,
    window: &mut Window,
    cx: &App,
) -> Option<(f32, f32)> {
    let progress = motion::since(closed, LEAVE, Easing::EaseOut, window, cx);
    let size = growth(motion::elapsed(opened, closed));
    (progress < 1.).then(|| leaving(size, progress))
}

fn leaving((opacity, scale): (f32, f32), progress: f32) -> (f32, f32) {
    let end = scale.min(0.9);
    (opacity * (1. - progress), scale + (end - scale) * progress)
}

/// Applies `change` to the open menu and handles its outcome.
pub(crate) fn update_menu(
    window: &mut Window,
    cx: &mut App,
    change: impl FnOnce(&mut MenuState) -> Outcome,
) {
    let outcome = match floats(window, cx).open.as_mut() {
        Some(Float {
            body: Body::Menu { state, .. },
            ..
        }) => change(state),
        _ => Outcome::Nothing,
    };
    settle(outcome, window, cx);
}

fn settle(outcome: Outcome, window: &mut Window, cx: &mut App) {
    match outcome {
        Outcome::Nothing => {}
        Outcome::Redraw => redraw(window, cx),
        Outcome::Rest(delay) => {
            let resting = window.spawn(cx, async move |cx| {
                cx.background_executor().timer(delay).await;
                let _ = cx.update(|window, cx| update_menu(window, cx, MenuState::rested));
            });
            if let Some(Float {
                body: Body::Menu { state, .. },
                ..
            }) = floats(window, cx).open.as_mut()
            {
                state.resting = Some(resting);
            }
            redraw(window, cx);
        }
        Outcome::Close(action) => {
            close(window, cx);
            if let Some(action) = action {
                action(window, cx);
            }
        }
        Outcome::Stay(action) => {
            action(window, cx);
            refresh_menu(window, cx);
        }
    }
}

/// Rebuilds the open menu, for example because its data has changed or finished
/// loading.
pub fn refresh_menu(window: &mut Window, cx: &mut App) {
    let Some(Float {
        body: Body::Menu { build, .. },
        generation,
        ..
    }) = open_in(window, cx)
    else {
        return;
    };
    let (build, generation) = (build.clone(), *generation);
    let menu = build(window, cx);
    if let Some(Float {
        body: Body::Menu { state, .. },
        ..
    }) = floats(window, cx)
        .open
        .as_mut()
        .filter(|open| open.generation == generation)
    {
        state.replace(menu);
    }
    window.refresh();
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gpui::{
        Context, Modifiers, Render, RenderOnce, TestAppContext, VisualTestContext, WindowHandle,
        div, point, prelude::*, px,
    };

    use super::*;
    use crate::{ContextMenu, Looks};

    /// An element with a context menu that records whether the menu is open.
    #[derive(IntoElement)]
    struct Row(Rc<Cell<bool>>);

    impl RenderOnce for Row {
        fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
            self.0.set(is_open(&"row".into(), window, cx));
            ContextMenu::new("row", div().h(px(40.)).w_full(), |_, _| Menu::new())
        }
    }

    /// Two rows with the same id on two shelves.
    #[derive(Default)]
    struct Page([Rc<Cell<bool>>; 2]);

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let shelves = self.0.iter().cloned().enumerate();
            div()
                .size_full()
                .children(shelves.map(|(at, row)| div().id(("shelf", at)).child(Row(row))))
                .child(FloatLayer::new())
        }
    }

    fn open_menu_of_row(window: WindowHandle<Page>, row: usize, cx: &mut TestAppContext) {
        let at = point(px(10.), px(20. + 40. * row as f32));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.simulate_mouse_move(at, None, Modifiers::default());
        cx.run_until_parked();
        cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn one_menu_is_open_in_all_windows(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init(cx, Looks::default()));
        let [one, other] = [(); 2].map(|()| cx.add_window(|_, _| Page::default()));
        cx.run_until_parked();
        for (window, row, expected) in [
            (one, 0, [[true, false], [false, false]]),
            (one, 1, [[false, true], [false, false]]),
            (other, 0, [[false, false], [true, false]]),
        ] {
            open_menu_of_row(window, row, cx);
            let open = [one, other].map(|window| {
                let rows = window.read_with(cx, |page, _| page.0.clone().map(|row| row.get()));
                rows.expect("the window should be open")
            });
            assert_eq!(open, expected);
        }
    }
}
