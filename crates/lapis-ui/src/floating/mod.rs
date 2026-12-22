//! What opens over everything else: menus, panels attached to a button, and
//! tooltips.
//!
//! One menu or panel is open at a time in the whole application. It is kept
//! in a global rather than in the element that opened it, so it stays open
//! while its row is rebuilt or scrolled out of a virtual list, and so it can
//! still be drawn while it leaves. [`FloatLayer`] draws it.
//!
//! Everything grows out of what opened it: centred over it, moved inwards only
//! where the window ends, scaled from the point of its edge that faces it.

mod layer;
mod place;
mod tip;
mod trigger;

use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, AnyWindowHandle, App, Bounds, ElementId, EntityId, FocusHandle, Global,
    GlobalElementId, IntoElement, MouseButton, Pixels, Subscription, Window, WindowId,
};
use gpui_base::{DeferredPopover, Easing, GlobalState};

use crate::menu::{Menu, MenuState, Outcome};
use crate::{Glass, motion};

pub use layer::FloatLayer;
pub(crate) use layer::OpenSubmenu;
pub(crate) use place::{Anchoring, Side};
pub use place::{FloatRegion, FloatRoom};
#[cfg(test)]
pub(crate) use tip::tip_text;
pub use tip::{TipAnchor, hide_tip, point_tip};
pub(crate) use tip::{correct_tip, flash_tip, hover_tip, scrolled};
pub(crate) use trigger::{
    ClickHandler, Opens, context_over, context_target, measured, measured_with_tip, opening,
};

/// How small a panel is when it starts to grow.
const SEED: f32 = 0.55;
const GROW: Duration = Duration::from_millis(300);
const FADE: Duration = Duration::from_millis(180);

pub(crate) type Handler = Rc<dyn Fn(&mut Window, &mut App)>;
type MenuBuilder = Rc<dyn Fn(&mut Window, &mut App) -> Menu>;
pub(crate) type PanelBuilder = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

/// What is inside the open panel.
enum Body {
    Menu {
        state: Box<MenuState>,
        /// Makes the menu anew after an item that leaves it open.
        build: MenuBuilder,
    },
    Panel {
        build: PanelBuilder,
        glass: Glass,
    },
}

/// Who opened something.
enum Owner {
    /// An element, by where it is: others may go by the same id elsewhere.
    Element(GlobalElementId),
    /// Something that has no element, or answers for one that has.
    Named(ElementId),
}

struct Float {
    window: AnyWindowHandle,
    owner: Owner,
    anchoring: Anchoring,
    /// The button of the pointer that opened it from its trigger, and closes it
    /// there again. Every other press outside closes it at once.
    toggles: Option<MouseButton>,
    body: Body,
    focus: FocusHandle,
    /// Where focus was before, to give it back.
    restore: Option<FocusHandle>,
    opened: Instant,
    /// The window was in use when it opened.
    in_use: bool,
    /// Names its animation and the ids inside.
    generation: usize,
    /// Tells popups of gpui-base that one opened after them is open.
    _popup: DeferredPopover,
}

/// A panel on its way out: drawn, but no longer reacting.
struct Leaving {
    float: Float,
    since: Instant,
    /// Its opacity and scale when it was closed.
    size: (f32, f32),
}

/// What is open in one window.
#[derive(Default)]
struct Floats {
    open: Option<Float>,
    leaving: Option<Leaving>,
    tip: Option<tip::Tip>,
    tips: usize,
    /// What has a tooltip and was last drawn under the pointer, and where.
    under: Option<(GlobalElementId, Bounds<Pixels>)>,
    /// The view the layer was last drawn in, to draw only that again.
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

/// Call once, before anything opens.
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

/// Whether what `id` opens is open, asked while drawing it or anything around
/// it. The same id elsewhere is another one.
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

/// Whether a menu or a panel is open in this window.
pub fn is_anything_open(window: &Window, cx: &App) -> bool {
    open_in(window, cx).is_some()
}

/// Draws the layer again, and nothing that is cached besides.
fn redraw(window: &mut Window, cx: &mut App) {
    match floats(window, cx).view {
        Some(view) => cx.notify(view),
        None => window.refresh(),
    }
}

/// Shows it, and returns the focus it has for the keys to go to.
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
        // One that has just gone took what it had open with it.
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
    // What opened it is drawn as pressed, wherever it is.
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

/// Opens a menu for something that has no element of its own to open it from,
/// such as the row the keyboard is at: under `at`, with the first item chosen.
/// `id` is that of the element it stands in for.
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

/// Opens a panel below a field one types into. The field keeps the focus, and
/// with it all keys; a press on it leaves the panel open. `content` must keep a
/// press from moving the focus.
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

/// Whether those are what is open in this window.
pub fn has_suggestions(id: &ElementId, window: &Window, cx: &App) -> bool {
    open_in(window, cx).is_some_and(|open| open.owner.is_named(id))
}

/// Calls `left` when the user goes to another window while that is open. A
/// window that is not in use can be told once more that it is not, or come to
/// the front for a moment because another one closed: neither is the user going
/// away.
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

/// Closes the menu or panel that is open in this window.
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

/// Opacity and scale of a panel this long after it opened.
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

/// Changes the open menu and does what the change asks for.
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

/// Makes the open menu anew, for what has changed since it opened, or because
/// what it waited for is there.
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
    use crate::{ContextMenu, Looks, tipped};

    /// Something with a menu, which takes note of whether that is open.
    #[derive(IntoElement)]
    struct Row(Rc<Cell<bool>>);

    impl RenderOnce for Row {
        fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
            self.0.set(is_open(&"row".into(), window, cx));
            ContextMenu::new("row", div().h(px(40.)).w_full(), |_, _| Menu::new())
        }
    }

    #[derive(Default)]
    struct Page {
        drawn: usize,
        /// How far the first thing on it has moved down.
        lower: f32,
        /// Two rows of the same name on two shelves.
        rows: [Rc<Cell<bool>>; 2],
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.drawn += 1;
            let shelves = self.rows.iter().cloned().enumerate();
            div()
                .size_full()
                .child(div().h(px(self.lower)))
                .child(tipped("mark", "why", div().size(px(40.))))
                .children(shelves.map(|(at, row)| div().id(("shelf", at)).child(Row(row))))
                .child(FloatLayer::new())
        }
    }

    fn over(window: WindowHandle<Page>, y: f32, cx: &mut TestAppContext) -> VisualTestContext {
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.simulate_mouse_move(point(px(10.), px(y)), None, Modifiers::default());
        cx.run_until_parked();
        cx
    }

    fn open_menu_of_row(window: WindowHandle<Page>, row: usize, cx: &mut TestAppContext) {
        let y = 60. + 40. * row as f32;
        let mut cx = over(window, y, cx);
        cx.simulate_mouse_down(
            point(px(10.), px(y)),
            MouseButton::Right,
            Modifiers::default(),
        );
        cx.run_until_parked();
    }

    fn is_menu_open(window: WindowHandle<Page>, cx: &mut TestAppContext) -> bool {
        let is_open = |_: &mut Page, window: &mut Window, cx: &mut Context<Page>| {
            is_anything_open(window, cx)
        };
        window.update(cx, is_open).expect("the window is there")
    }

    #[gpui::test]
    fn a_tip_shows_in_the_window_the_pointer_is_in(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init(cx, Looks::default()));
        let windows = [(); 2].map(|()| cx.add_window(|_, _| Page::default()));
        cx.run_until_parked();
        for window in windows {
            over(window, 300., cx);
            let mut cx = over(window, 10., cx);
            let before = window.read_with(&cx, |page, _| page.drawn).expect("open");
            cx.executor().advance_clock(TIP_WAIT);
            cx.run_until_parked();
            let after = window.read_with(&cx, |page, _| page.drawn).expect("open");
            assert!(after > before);
            over(window, 300., &mut cx);
        }
    }

    #[gpui::test]
    fn a_tip_goes_where_its_control_goes(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init(cx, Looks::default()));
        for way in [&[10., 20., 200.][..], &[200.]] {
            let window = cx.add_window(|_, _| Page::default());
            cx.run_until_parked();
            let mut cx = over(window, 30., cx);
            for &lower in way {
                let moved = window.update(&mut cx, |page, _, cx| {
                    page.lower = lower;
                    cx.notify();
                });
                moved.expect("the window is there");
                cx.run_until_parked();
                let anchor = cx.update(|window, cx| tip::anchor(window, cx));
                let is_under = lower <= 30.;
                assert_eq!(anchor.map(|it| it.top()), is_under.then_some(px(lower)));
                cx.executor().advance_clock(TIP_WAIT);
            }
        }
    }

    #[gpui::test]
    fn one_menu_is_open_in_all_windows(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init(cx, Looks::default()));
        let [one, other] = [(); 2].map(|()| cx.add_window(|_, _| Page::default()));
        cx.run_until_parked();
        open_menu_of_row(one, 0, cx);
        assert!(is_menu_open(one, cx));
        open_menu_of_row(other, 0, cx);
        assert_eq!([one, other].map(|it| is_menu_open(it, cx)), [false, true]);
        let was_told = one.read_with(cx, |page, _| !page.rows[0].get());
        assert!(was_told.expect("the window is there"));
    }

    #[gpui::test]
    fn of_two_with_the_same_name_only_one_is_open(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init(cx, Looks::default()));
        let window = cx.add_window(|_, _| Page::default());
        cx.run_until_parked();
        for row in [0, 1] {
            open_menu_of_row(window, row, cx);
            let open = window.read_with(cx, |page, _| page.rows.clone().map(|row| row.get()));
            assert_eq!(open.expect("the window is there"), [row == 0, row == 1]);
        }
    }

    const TIP_WAIT: Duration = Duration::from_millis(600);
}
