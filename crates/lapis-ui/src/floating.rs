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

use std::cell::{Cell, RefCell};
use std::panic::Location;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, DispatchPhase, Effect, Element, ElementId, EntityId,
    FocusHandle, Global, GlobalElementId, Hitbox, HitboxBehavior, InspectorElementId, IntoElement,
    KeyDownEvent, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, Position,
    RenderOnce, ScrollEvent, SharedString, Size, Style, Subscription, Task, Window, WindowId,
    canvas, deferred, div, point, prelude::*, px,
};
use gpui_base::{DeferredPopover, Easing, FocusTrapElement as _, GlobalState, POPUP_PRIORITY};

use crate::menu::{Menu, MenuState, Outcome, menu_panel};
use crate::{ActiveTheme, Glass, focus, motion};

/// Distance everything keeps from the edges of the window.
pub(crate) const WINDOW_MARGIN: f32 = 8.;
/// Between a panel and what it stands clear of.
const GAP: f32 = 8.;
/// Above dialogs and the popups of gpui-base.
const PRIORITY: usize = POPUP_PRIORITY + 1;
/// How small a panel is when it starts to grow.
const SEED: f32 = 0.55;
/// The same for a submenu, which comes out beside a menu that is there already.
const SUBMENU_SEED: f32 = 0.9;
const GROW: Duration = Duration::from_millis(300);
const FADE: Duration = Duration::from_millis(180);
const LEAVE: Duration = Duration::from_millis(200);
/// The pointer rests this long on a control before its tooltip shows.
const TIP_DELAY: Duration = Duration::from_millis(520);
/// How long a tooltip stays that says what a click just did.
const TIP_FLASH: Duration = Duration::from_millis(1300);

pub(crate) type Handler = Rc<dyn Fn(&mut Window, &mut App)>;
type MenuBuilder = Rc<dyn Fn(&mut Window, &mut App) -> Menu>;
pub(crate) type PanelBuilder = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

/// A part of the window that what opens from inside it stays clear of, such
/// as the player bar: panels opened from its buttons float over the whole bar
/// and not over the button. Put [`Self::measure`] into that part, and hand
/// the region to the menus and popovers in it.
#[derive(Clone, Default)]
pub struct FloatRegion(Rc<Cell<Bounds<Pixels>>>);

impl FloatRegion {
    pub fn new() -> Self {
        Self::default()
    }

    /// Where it was drawn last, in the window.
    pub fn bounds(&self) -> Bounds<Pixels> {
        self.0.get()
    }

    /// An invisible child that fills its `relative` parent and remembers where
    /// that is.
    pub fn measure(&self) -> impl IntoElement + use<> {
        let bounds = self.0.clone();
        canvas(move |at, _, _| bounds.set(at), |_, _, _, _| {})
            .absolute()
            .inset_0()
            .size_full()
    }
}

/// For a window that shows only a part of itself, with nothing behind that
/// but what other programs show: where in it something may open, and where
/// something has. Glass needs something to be made of, so what opens there is
/// solid.
#[derive(Clone, Default)]
pub struct FloatRoom(Rc<RefCell<RoomState>>);

#[derive(Default)]
struct RoomState {
    area: Bounds<Pixels>,
    taken: Vec<Bounds<Pixels>>,
}

impl FloatRoom {
    pub fn new() -> Self {
        Self::default()
    }

    /// Call before the layer is rendered.
    pub fn set_area(&self, area: Bounds<Pixels>) {
        self.0.borrow_mut().area = area;
    }

    /// Known when everything has been laid out.
    pub fn taken(&self) -> Vec<Bounds<Pixels>> {
        self.0.borrow().taken.clone()
    }

    fn area(&self) -> Bounds<Pixels> {
        self.0.borrow().area
    }
}

/// On which side of its trigger something opens, if there is room.
#[derive(Clone, Default)]
pub(crate) struct Side {
    pub above: bool,
    pub clear: Option<FloatRegion>,
}

/// Where a floating panel belongs.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Anchoring {
    /// Its corner at the pointer, for a context menu.
    Pointer(Point<Pixels>),
    /// Centred on `trigger`, clear of `clear`.
    Trigger {
        trigger: Bounds<Pixels>,
        clear: Bounds<Pixels>,
        above: bool,
    },
    /// Next to the item of a menu, for its submenu.
    Beside(Bounds<Pixels>),
}

impl Anchoring {
    /// The same, seen from another point.
    fn moved(self, by: Point<Pixels>) -> Self {
        let moved = |bounds: Bounds<Pixels>| Bounds::new(bounds.origin + by, bounds.size);
        match self {
            Self::Pointer(at) => Self::Pointer(at + by),
            Self::Trigger {
                trigger,
                clear,
                above,
            } => Self::Trigger {
                trigger: moved(trigger),
                clear: moved(clear),
                above,
            },
            Self::Beside(item) => Self::Beside(moved(item)),
        }
    }
}

#[derive(Debug, PartialEq)]
struct Placed {
    origin: Point<Pixels>,
    /// The point that stays where it is while the panel grows, from its origin.
    seed: Point<Pixels>,
}

fn place(
    anchoring: Anchoring,
    panel: Size<Pixels>,
    radius: Pixels,
    window: Size<Pixels>,
) -> Placed {
    let margin = px(WINDOW_MARGIN);
    // The start wins where the panel is larger than the window.
    let within =
        |value: Pixels, length: Pixels, room: Pixels| value.min(room - length - margin).max(margin);
    match anchoring {
        Anchoring::Pointer(at) => {
            let fits = at.x + panel.width <= window.width - margin;
            let x = if fits {
                at.x
            } else {
                (at.x - panel.width).max(margin)
            };
            let up = at.y + panel.height > window.height - margin;
            let y = if up {
                (at.y - panel.height).max(margin)
            } else {
                at.y
            };
            let origin = point(x, y);
            Placed {
                origin,
                seed: point(at.x - x, (at.y - y).clamp(px(0.), panel.height)),
            }
        }
        Anchoring::Trigger {
            trigger,
            clear,
            above,
        } => {
            let middle = trigger.center().x;
            let x = within(middle - panel.width / 2., panel.width, window.width);
            let over = clear.top() - px(GAP) - panel.height;
            let under = clear.bottom() + px(GAP);
            let fits_under = under + panel.height <= window.height - margin;
            let above = if above {
                over >= margin || !fits_under
            } else {
                !fits_under
            };
            let y = if above { over.max(margin) } else { under };
            Placed {
                origin: point(x, y),
                seed: point(
                    (middle - x).min(panel.width - radius).max(radius),
                    if above { panel.height } else { px(0.) },
                ),
            }
        }
        Anchoring::Beside(item) => {
            let right = item.right() + px(2.);
            let fits = right + panel.width <= window.width - margin;
            let x = if fits {
                right
            } else {
                item.left() - px(2.) - panel.width
            };
            let y = within(item.top() - px(5.), panel.height, window.height);
            Placed {
                origin: point(x, y),
                seed: point(if fits { px(0.) } else { panel.width }, px(20.)),
            }
        }
    }
}

/// What is inside the open panel.
enum Body {
    Menu {
        state: Box<MenuState>,
        /// Makes the menu anew after an item that leaves it open.
        build: MenuBuilder,
    },
    Panel {
        build: PanelBuilder,
        radius: Pixels,
        /// How much of the window's colour is mixed into its glass.
        backing: f32,
    },
}

struct Float {
    window: WindowId,
    /// Who opened it: the id of a trigger or of a context menu target.
    owner: ElementId,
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
    opacity: f32,
    scale: f32,
}

#[derive(Default)]
struct Host {
    open: Option<Float>,
    leaving: Option<Leaving>,
    generation: usize,
    /// The view the layer was last drawn in, to draw only that again.
    view: Option<EntityId>,
    tip: Option<Tip>,
    tips: usize,
}

impl Global for Host {}

/// Whether `owner` is what the open menu or panel belongs to.
pub fn is_open(owner: &ElementId, cx: &App) -> bool {
    cx.try_global::<Host>()
        .and_then(|host| host.open.as_ref())
        .is_some_and(|open| open.owner == *owner)
}

/// Whether a menu or a panel is open in this window.
pub fn is_anything_open(window: &Window, cx: &App) -> bool {
    let window = window.window_handle().window_id();
    cx.try_global::<Host>()
        .and_then(|host| host.open.as_ref())
        .is_some_and(|open| open.window == window)
}

/// Draws the layer again, and nothing that is cached besides.
fn redraw(window: &mut Window, cx: &mut App) {
    match cx.default_global::<Host>().view {
        Some(view) => cx.notify(view),
        None => window.refresh(),
    }
}

fn open(
    owner: ElementId,
    anchoring: Anchoring,
    toggles: Option<MouseButton>,
    body: Body,
    window: &mut Window,
    cx: &mut App,
) {
    open_with(owner, anchoring, toggles, body, true, window, cx);
}

fn open_with(
    owner: ElementId,
    anchoring: Anchoring,
    toggles: Option<MouseButton>,
    body: Body,
    takes_focus: bool,
    window: &mut Window,
    cx: &mut App,
) {
    close(window, cx);
    hide_tip(window, cx);
    let focus = cx.focus_handle();
    let restore = window.focused(cx);
    let popup = GlobalState::register_deferred_popover(cx);
    let window_id = window.window_handle().window_id();
    let host = cx.default_global::<Host>();
    host.generation += 1;
    host.open = Some(Float {
        window: window_id,
        owner,
        anchoring,
        toggles,
        body,
        focus: focus.clone(),
        restore,
        opened: Instant::now(),
        in_use: window.is_window_active(),
        generation: host.generation,
        _popup: popup,
    });
    if takes_focus {
        focus.focus(window, cx);
    }
    // What opened it is drawn as pressed, wherever it is.
    window.refresh();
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
pub fn open_menu(
    id: impl Into<ElementId>,
    at: Bounds<Pixels>,
    menu: impl Fn(&mut Window, &mut App) -> Menu + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let body = menu_body(Rc::new(menu), true, window, cx);
    let anchoring = Anchoring::Pointer(at.bottom_left());
    open(id.into(), anchoring, None, body, window, cx);
}

/// Opens a panel below a field one types into. The field keeps the focus, and
/// with it all keys; a press on it leaves the panel open. `content` must keep a
/// press from moving the focus. `backing` is how much of the window's colour the
/// glass has.
pub fn open_suggestions<E: IntoElement>(
    id: &ElementId,
    field: Bounds<Pixels>,
    (radius, backing): (Pixels, f32),
    content: impl Fn(&mut Window, &mut App) -> E + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let body = Body::Panel {
        build: Rc::new(move |window, cx| content(window, cx).into_any_element()),
        radius,
        backing,
    };
    let anchoring = Anchoring::Trigger {
        trigger: field,
        clear: field,
        above: false,
    };
    let toggles = Some(MouseButton::Left);
    open_with(id.clone(), anchoring, toggles, body, false, window, cx);
}

/// Whether that is what is open.
pub fn has_suggestions(id: &ElementId, cx: &App) -> bool {
    is_open(id, cx)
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
        let open = cx.default_global::<Host>().open.as_ref();
        let was_used = open.is_some_and(|open| open.owner == id && open.in_use);
        if was_used && !window.is_window_active() {
            left(this, window, cx);
        }
    })
}

/// Closes whatever menu or panel is open.
pub fn close(window: &mut Window, cx: &mut App) {
    let Some(open) = cx.default_global::<Host>().open.take() else {
        return;
    };
    if open.focus.contains_focused(window, cx) {
        match &open.restore {
            Some(previous) => previous.focus(window, cx),
            None => window.blur(cx),
        }
    }
    let (opacity, scale) = growth(motion::elapsed(open.opened, Instant::now()));
    cx.global_mut::<Host>().leaving = Some(Leaving {
        float: open,
        since: Instant::now(),
        opacity,
        scale,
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
    let outcome = match cx.default_global::<Host>().open.as_mut() {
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
            }) = cx.default_global::<Host>().open.as_mut()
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
            rebuild_menu(window, cx);
        }
    }
}

/// Builds the open menu again, for one that waits for what is to be in it.
pub fn refresh_menu(window: &mut Window, cx: &mut App) {
    if cx.has_global::<Host>() {
        rebuild_menu(window, cx);
    }
}

/// Makes the open menu anew, for what has changed since it opened.
fn rebuild_menu(window: &mut Window, cx: &mut App) {
    let Some(Float {
        body: Body::Menu { build, .. },
        generation,
        ..
    }) = &cx.default_global::<Host>().open
    else {
        return;
    };
    let (build, generation) = (build.clone(), *generation);
    let menu = build(window, cx);
    if let Some(Float {
        body: Body::Menu { state, .. },
        ..
    }) = cx
        .default_global::<Host>()
        .open
        .as_mut()
        .filter(|open| open.generation == generation)
    {
        state.replace(menu);
    }
    window.refresh();
}

/// Which presses close what is open. They reach what they land on all the same.
struct Dismiss {
    /// The trigger, and the button that is for it to answer.
    except: Option<(MouseButton, Bounds<Pixels>)>,
    /// Where the submenu is.
    submenu: Rc<Cell<Bounds<Pixels>>>,
}

/// Lays its child out on its own, puts it where it belongs and grows it from
/// there. It takes no room itself.
struct Growing {
    child: AnyElement,
    anchoring: Anchoring,
    radius: Pixels,
    effect: Effect,
    dismiss: Option<Dismiss>,
    room: Option<FloatRoom>,
    /// Receives where it is.
    placed: Option<Rc<Cell<Bounds<Pixels>>>>,
}

impl Element for Growing {
    type RequestLayoutState = ();
    type PrepaintState = Bounds<Pixels>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style = Style {
            position: Position::Absolute,
            ..Style::default()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Bounds<Pixels> {
        let available = Size {
            width: AvailableSpace::MaxContent,
            height: AvailableSpace::MaxContent,
        };
        let size = self.child.layout_as_root(available, window, cx);
        let area = match &self.room {
            Some(room) => room.area(),
            None => Bounds::new(Point::default(), window.viewport_size()),
        };
        let zero = Point::default();
        let anchoring = self.anchoring.moved(zero - area.origin);
        let placed = place(anchoring, size, self.radius, area.size);
        let origin = window.pixel_snap_point(placed.origin + area.origin);
        let bounds = Bounds::new(origin, size);
        if let Some(room) = &self.room {
            room.0.borrow_mut().taken.push(bounds);
        }
        self.effect = self.effect.origin(placed.seed.x, placed.seed.y);
        let child = &mut self.child;
        window.prepaint_effect(bounds, &self.effect, |window| {
            child.prepaint_at(bounds.origin, window, cx);
        });
        if let Some(placed) = &self.placed {
            placed.set(bounds);
        }
        bounds
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        bounds: &mut Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(Dismiss { except, submenu }) = self.dismiss.take() {
            let bounds = *bounds;
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                let kept = except.is_some_and(|(button, trigger)| {
                    button == event.button && trigger.contains(&event.position)
                });
                if phase == DispatchPhase::Capture
                    && !kept
                    && !bounds.contains(&event.position)
                    && !submenu.get().contains(&event.position)
                {
                    close(window, cx);
                }
            });
        }
        let child = &mut self.child;
        window.paint_effect(*bounds, &self.effect, |window| child.paint(window, cx));
    }
}

/// Draws the open menu, panel or tooltip of its window, above everything
/// else. Mount one as the last child of the root of every window.
#[derive(IntoElement, Default)]
pub struct FloatLayer {
    room: Option<FloatRoom>,
}

impl FloatLayer {
    pub fn new() -> Self {
        Self::default()
    }

    /// For a window that is not all there.
    pub fn within(mut self, room: &FloatRoom) -> Self {
        self.room = Some(room.clone());
        self
    }
}

/// What a float is made of: the effect that draws it, and `content` with what
/// belongs to it.
fn made(
    content: impl IntoElement,
    (radius, backing): (Pixels, f32),
    room: Option<&FloatRoom>,
    theme: &crate::Theme,
) -> (gpui::Div, Effect) {
    let content = div().child(content);
    if room.is_none() {
        return (content, Glass::small(radius).backing(backing).effect(theme));
    }
    let solid = content
        .rounded(radius)
        .bg(theme.floating)
        .border_1()
        .border_color(theme.border_strong)
        .shadow(theme.shadow_floating());
    (solid, Effect::new())
}

/// What is drawn for one float.
struct Content {
    root: AnyElement,
    submenu: Option<OpenSubmenu>,
    radius: Pixels,
    backing: f32,
    anchoring: Anchoring,
    generation: usize,
    focus: FocusHandle,
    toggles: Option<MouseButton>,
}

/// The submenu that is open.
pub(crate) struct OpenSubmenu {
    /// Where the item is that it belongs to.
    pub item: Bounds<Pixels>,
    pub panel: AnyElement,
    pub opened: Instant,
}

/// Builds what the open float of this window shows, or the one leaving.
fn content(
    leaving: bool,
    room: Option<&FloatRoom>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Content> {
    let window_id = window.window_handle().window_id();
    let host = cx.try_global::<Host>()?;
    let float = if leaving {
        host.leaving.as_ref().map(|leaving| &leaving.float)
    } else {
        host.open.as_ref()
    }
    .filter(|float| float.window == window_id)?;

    let (anchoring, generation, toggles) = (float.anchoring, float.generation, float.toggles);
    let focus = float.focus.clone();
    let mut backing = 0.;
    let (root, submenu, radius) = match &float.body {
        Body::Menu { state, .. } => {
            let height = match room {
                Some(room) => room.area().size.height,
                None => window.viewport_size().height,
            };
            let max_height = height - px(WINDOW_MARGIN * 2.);
            let (root, submenu) = menu_panel(state, !leaving, max_height, cx);
            (root, submenu, cx.theme().radius_lg)
        }
        Body::Panel {
            build,
            radius,
            backing: mixed,
        } => {
            let (build, radius) = (build.clone(), *radius);
            backing = *mixed;
            (build(window, cx), None, radius)
        }
    };
    Some(Content {
        root,
        submenu,
        radius,
        backing,
        anchoring,
        generation,
        focus,
        toggles,
    })
}

/// A panel of glass in the interface's type, to be grown by [`Growing`].
fn frame(content: AnyElement, live: bool, cx: &App) -> gpui::Stateful<gpui::Div> {
    let theme = cx.theme();
    div()
        .id("panel")
        .relative()
        .font(theme.font())
        .text_size(theme.text_body)
        .text_color(theme.text)
        .occlude()
        .child(content)
        // One on its way out no longer reacts.
        .when(!live, |panel| {
            panel.child(div().absolute().inset_0().occlude())
        })
}

fn on_key(event: &KeyDownEvent, window: &mut Window, cx: &mut App) {
    let keystroke = &event.keystroke;
    if keystroke.modifiers.modified() {
        return;
    }
    let key = keystroke.key.as_str();
    let outcome = match cx.default_global::<Host>().open.as_mut() {
        Some(Float {
            body: Body::Menu { state, .. },
            ..
        }) => state
            .key(key)
            .or_else(|| state.typed(keystroke.key_char.as_deref().unwrap_or(key))),
        Some(_) if key == "escape" => Some(Outcome::Close(None)),
        _ => None,
    };
    if let Some(outcome) = outcome {
        cx.stop_propagation();
        settle(outcome, window, cx);
    }
}

/// The open float.
fn draw_open(room: Option<&FloatRoom>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let content = content(false, room, window, cx)?;
    let look = (content.radius, content.backing);
    let opened = cx.global::<Host>().open.as_ref()?.opened;
    let age = |since: Instant| {
        if cx.reduce_motion() {
            return GROW;
        }
        let elapsed = motion::elapsed(since, Instant::now());
        if elapsed < GROW {
            window.request_animation_frame();
        }
        elapsed
    };
    let (opacity, scale) = growth(age(opened));
    let submenu_age = content.submenu.as_ref().map(|submenu| age(submenu.opened));
    let panel = frame(content.root, true, cx)
        .key_context(focus::MENU)
        .on_key_down(on_key)
        // Keeps Tab from moving focus out of what is open.
        .focus_trap("float", &content.focus);
    let beside = Rc::new(Cell::new(Bounds::default()));
    let (panel, effect) = made(panel, look, room, cx.theme());
    let growing = Growing {
        child: panel.id(("float", content.generation)).into_any_element(),
        anchoring: content.anchoring,
        radius: content.radius,
        effect: effect.opacity(opacity).scale(scale),
        room: room.cloned(),
        dismiss: Some(Dismiss {
            except: match content.anchoring {
                Anchoring::Trigger { trigger, .. } => {
                    content.toggles.map(|button| (button, trigger))
                }
                _ => None,
            },
            submenu: beside.clone(),
        }),
        placed: None,
    };
    let submenu = content.submenu.map(|submenu| {
        let (opacity, scale) = grown(SUBMENU_SEED, submenu_age.unwrap_or(GROW));
        let panel = frame(submenu.panel, true, cx);
        let (panel, effect) = made(panel, look, room, cx.theme());
        Growing {
            child: panel.into_any_element(),
            anchoring: Anchoring::Beside(submenu.item),
            radius: content.radius,
            effect: effect.opacity(opacity).scale(scale),
            room: room.cloned(),
            dismiss: None,
            placed: Some(beside),
        }
    });
    Some(div().child(growing).children(submenu).into_any_element())
}

/// The float that was closed last, until it is gone.
fn draw_leaving(room: Option<&FloatRoom>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let leaving = cx.try_global::<Host>()?.leaving.as_ref()?;
    let (since, opacity, scale) = (leaving.since, leaving.opacity, leaving.scale);
    let progress = motion::since(since, LEAVE, Easing::EaseOut, window, cx);
    if progress >= 1. {
        cx.global_mut::<Host>().leaving = None;
        return None;
    }
    let content = content(true, room, window, cx)?;
    let look = (content.radius, content.backing);
    let gone = |effect: Effect, opacity: f32, scale: f32| {
        let end = scale.min(0.9);
        effect
            .opacity(opacity * (1. - progress))
            .scale(scale + (end - scale) * progress)
    };
    let root = frame(content.root, false, cx);
    let (root, effect) = made(root, look, room, cx.theme());
    let root = Growing {
        child: root.id(("float", content.generation)).into_any_element(),
        anchoring: content.anchoring,
        radius: content.radius,
        effect: gone(effect, opacity, scale),
        room: room.cloned(),
        dismiss: None,
        placed: None,
    };
    let submenu = content.submenu.map(|submenu| {
        let (opacity, scale) = grown(SUBMENU_SEED, since.duration_since(submenu.opened));
        let panel = frame(submenu.panel, false, cx);
        let (panel, effect) = made(panel, look, room, cx.theme());
        Growing {
            child: panel.into_any_element(),
            anchoring: Anchoring::Beside(submenu.item),
            radius: content.radius,
            effect: gone(effect, opacity, scale),
            room: room.cloned(),
            dismiss: None,
            placed: None,
        }
    });
    Some(div().child(root).children(submenu).into_any_element())
}

impl RenderOnce for FloatLayer {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let window_id = window.window_handle().window_id();
        let view = window.current_view();
        let host = cx.default_global::<Host>();
        let mine = |float: &Float| float.window == window_id;
        if host.open.as_ref().is_some_and(mine)
            || host
                .leaving
                .as_ref()
                .is_some_and(|leaving| mine(&leaving.float))
            || host.tip.as_ref().is_some_and(|tip| tip.window == window_id)
            || host.view.is_none()
        {
            host.view = Some(view);
        }
        let room = self.room.as_ref();
        if let Some(room) = room {
            room.0.borrow_mut().taken.clear();
        }
        let leaving = draw_leaving(room, window, cx);
        let open = draw_open(room, window, cx);
        let tip = draw_tip(room, window, cx);
        // A press or a scroll moves on from what a tooltip is about, also from
        // one that is only on its way.
        let watch = canvas(
            |_, _, _| {},
            |_, _, window, _| {
                window.on_mouse_event(|_: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        hide_tip(window, cx);
                    }
                });
                window.on_mouse_event(|_: &ScrollEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        hide_tip(window, cx);
                    }
                });
                // What it is about may have moved or gone since, and then
                // nobody says that the pointer has left it.
                window.on_mouse_event(|event: &MouseMoveEvent, phase, window, cx| {
                    let tip = cx.default_global::<Host>().tip.as_ref();
                    let is_left =
                        tip.is_some_and(|tip| tip.rests && !tip.anchor.contains(&event.position));
                    if phase == DispatchPhase::Capture && is_left {
                        hide_tip(window, cx);
                    }
                });
            },
        );
        let layer = div().child(watch);
        if leaving.is_none() && open.is_none() && tip.is_none() {
            return layer;
        }
        layer.child(
            deferred(div().children(leaving).children(open).children(tip)).with_priority(PRIORITY),
        )
    }
}

// ---------------------------------------------------------------- tooltips

enum TipState {
    /// Until the pointer has rested long enough. Dropping the task cancels it.
    Waiting(#[allow(dead_code)] Task<()>),
    Shown(Instant),
    Leaving(Instant),
}

struct Tip {
    window: WindowId,
    owner: (ElementId, Point<Pixels>),
    anchor: Bounds<Pixels>,
    clear: Bounds<Pixels>,
    text: SharedString,
    state: TipState,
    /// There for as long as the pointer rests on the anchor.
    rests: bool,
    /// Tells the timers of one tooltip from those of the next.
    number: usize,
}

/// Changes the tooltip after a while, unless another one has taken its place.
fn later(
    number: usize,
    delay: Duration,
    window: &Window,
    cx: &mut App,
    change: impl FnOnce(&mut Tip) + 'static,
) -> Task<()> {
    window.spawn(cx, async move |cx| {
        cx.background_executor().timer(delay).await;
        let _ = cx.update(|window, cx| {
            let host = cx.default_global::<Host>();
            if let Some(tip) = host.tip.as_mut().filter(|tip| tip.number == number) {
                change(tip);
                redraw(window, cx);
            }
        });
    })
}

/// The pointer came to rest on a control with a tooltip, or left it.
pub(crate) fn hover_tip(
    id: &ElementId,
    anchor: Bounds<Pixels>,
    text: &SharedString,
    hovered: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let owner = (id.clone(), anchor.origin);
    let host = cx.default_global::<Host>();
    if !hovered {
        if host.tip.as_ref().is_some_and(|tip| tip.owner == owner) {
            hide_tip(window, cx);
        }
        return;
    }
    // A tooltip would lie over what is open.
    if host.open.is_some() {
        return;
    }
    host.tips += 1;
    let number = host.tips;
    let window_id = window.window_handle().window_id();
    let task = later(number, TIP_DELAY, window, cx, |tip| {
        tip.state = TipState::Shown(Instant::now());
    });
    cx.global_mut::<Host>().tip = Some(Tip {
        window: window_id,
        owner,
        anchor,
        clear: anchor,
        text: text.clone(),
        state: TipState::Waiting(task),
        rests: true,
        number,
    });
}

/// Shows a tooltip at once: at a point the pointer is choosing, such as a time
/// on the progress rim, until [`hide_tip`].
pub fn point_tip(
    id: &ElementId,
    at: Point<Pixels>,
    text: SharedString,
    window: &mut Window,
    cx: &mut App,
) {
    let anchor = Bounds::new(at, Size::default());
    show_tip(id, anchor, text, window, cx);
}

fn show_tip(
    id: &ElementId,
    anchor: Bounds<Pixels>,
    text: SharedString,
    window: &mut Window,
    cx: &mut App,
) -> usize {
    let window_id = window.window_handle().window_id();
    let host = cx.default_global::<Host>();
    host.tips += 1;
    let number = host.tips;
    // One that is already up changes in place.
    let since = match &host.tip {
        Some(Tip {
            state: TipState::Shown(since),
            ..
        }) => *since,
        _ => Instant::now(),
    };
    host.tip = Some(Tip {
        window: window_id,
        owner: (id.clone(), anchor.origin),
        anchor,
        clear: anchor,
        text,
        state: TipState::Shown(since),
        rests: false,
        number,
    });
    redraw(window, cx);
    number
}

/// Says what a click on the control at `anchor` just did, for a moment.
pub(crate) fn flash_tip(
    id: &ElementId,
    anchor: Bounds<Pixels>,
    text: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut App,
) {
    let number = show_tip(id, anchor, text.into(), window, cx);
    later(number, TIP_FLASH, window, cx, |tip| {
        tip.state = TipState::Leaving(Instant::now());
    })
    .detach();
}

/// Takes back what is said about a control that has something else to say now.
pub(crate) fn correct_tip(
    id: &ElementId,
    at: Bounds<Pixels>,
    text: &SharedString,
    window: &mut Window,
    cx: &mut App,
) {
    let tip = cx.default_global::<Host>().tip.as_ref();
    let is_wrong = tip.is_some_and(|tip| {
        tip.rests && tip.owner.0 == *id && tip.owner.1 == at.origin && tip.text != *text
    });
    if is_wrong {
        window.defer(cx, hide_tip);
    }
}

/// Takes a tooltip away whose control goes without the pointer leaving it.
pub fn hide_tip(window: &mut Window, cx: &mut App) {
    let host = cx.default_global::<Host>();
    match host.tip.as_mut().map(|tip| &mut tip.state) {
        Some(TipState::Waiting(_)) => host.tip = None,
        Some(state @ TipState::Shown(_)) => {
            *state = TipState::Leaving(Instant::now());
            redraw(window, cx);
        }
        Some(TipState::Leaving(_)) | None => {}
    }
}

/// What a tip was about has moved from under the pointer, or a moment later
/// will have.
pub(crate) fn scrolled(window: &mut Window, cx: &mut App) {
    let has_tip = |host: &Host| {
        let tip = host.tip.as_ref();
        tip.is_some_and(|tip| !matches!(tip.state, TipState::Leaving(_)))
    };
    if cx.try_global::<Host>().is_some_and(has_tip) {
        window.defer(cx, hide_tip);
    }
}

fn draw_tip(room: Option<&FloatRoom>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let window_id = window.window_handle().window_id();
    let tip = cx.try_global::<Host>()?.tip.as_ref()?;
    if tip.window != window_id {
        return None;
    }
    let (shown, scale) = match tip.state {
        TipState::Waiting(_) => (None, 1.),
        TipState::Shown(since) => {
            let grown = motion::since(since, GROW, motion::EMPHASIZED_OUT, window, cx);
            let faded = motion::since(since, FADE, Easing::EaseOut, window, cx);
            (Some(faded), 0.8 + 0.2 * grown)
        }
        TipState::Leaving(since) => {
            let gone = motion::since(since, FADE, Easing::EaseOut, window, cx);
            if gone >= 1. {
                cx.global_mut::<Host>().tip = None;
                return None;
            }
            (Some(1. - gone), 1. - 0.2 * gone)
        }
    };
    let tip = cx.global::<Host>().tip.as_ref()?;
    let (anchor, clear, text) = (tip.anchor, tip.clear, tip.text.clone());
    let theme = cx.theme();
    let radius = theme.radius_md;
    let bubble = shown.map(|opacity| {
        let words = div()
            .px(px(9.))
            .py(px(5.))
            .font(theme.font())
            .text_size(theme.text_small)
            .text_color(theme.text)
            .whitespace_nowrap()
            .child(text);
        let (words, effect) = made(words, (radius, 0.), room, theme);
        Growing {
            child: words.into_any_element(),
            anchoring: Anchoring::Trigger {
                trigger: anchor,
                clear,
                above: true,
            },
            radius,
            effect: effect.opacity(opacity).scale(scale),
            room: room.cloned(),
            dismiss: None,
            placed: None,
        }
    });
    Some(div().children(bubble).into_any_element())
}

/// A control that says something about itself where it stands: what a key just
/// did to it, or why nothing happened. Buttons take one; put anything else
/// into [`Self::wrap`].
#[derive(Clone, Default)]
pub struct TipAnchor(Rc<Cell<Bounds<Pixels>>>);

impl TipAnchor {
    pub fn new() -> Self {
        Self::default()
    }

    /// `child`, remembering where it is.
    pub fn wrap(&self, child: impl IntoElement) -> impl IntoElement {
        measured(child, self.0.clone())
    }

    /// Says `text` above the control at once, for a moment.
    pub fn flash(&self, text: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
        flash_tip(&"tip-anchor".into(), self.0.get(), text, window, cx);
    }

    pub(crate) fn bounds(&self) -> Bounds<Pixels> {
        self.0.get()
    }

    pub(crate) fn cell(&self) -> Rc<Cell<Bounds<Pixels>>> {
        self.0.clone()
    }
}

// ---------------------------------------------------------------- triggers

/// The menu of a right press.
#[derive(Clone)]
struct Context {
    owner: ElementId,
    build: MenuBuilder,
    /// Opens above the child, clear of this region if there is one, instead of
    /// at the pointer.
    over: Option<Option<FloatRegion>>,
    /// Opens it with the menu key as well, while the child has this focus.
    focus: Option<FocusHandle>,
}

impl Context {
    fn open(
        &self,
        child: Bounds<Pixels>,
        at: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let toggles = self.over.as_ref().map(|_| MouseButton::Right);
        if toggles.is_some() && is_open(&self.owner, cx) {
            return close(window, cx);
        }
        let body = menu_body(self.build.clone(), at.is_none(), window, cx);
        let anchoring = match &self.over {
            None => Anchoring::Pointer(at.unwrap_or(child.bottom_left())),
            Some(region) => Anchoring::Trigger {
                trigger: child,
                clear: region.as_ref().map_or(child, |region| region.0.get()),
                above: true,
            },
        };
        open(self.owner.clone(), anchoring, toggles, body, window, cx);
    }
}

/// Lays its child out untouched and adds what a trigger needs around it.
struct TriggerFrame {
    child: AnyElement,
    /// Receives where the child was laid out.
    bounds: Option<Rc<Cell<Bounds<Pixels>>>>,
    /// Called on a left press over the child.
    on_press: Option<Handler>,
    /// What a right press over the child opens.
    context: Option<Context>,
}

impl TriggerFrame {
    fn new(child: AnyElement) -> Self {
        Self {
            child,
            bounds: None,
            on_press: None,
            context: None,
        }
    }
}

/// `child`, writing where it is into `bounds`.
pub(crate) fn measured(
    child: impl IntoElement,
    bounds: Rc<Cell<Bounds<Pixels>>>,
) -> impl IntoElement {
    TriggerFrame {
        bounds: Some(bounds),
        ..TriggerFrame::new(child.into_any_element())
    }
}

/// What a trigger opens.
pub(crate) enum Opens {
    Menu(MenuBuilder),
    Panel { build: PanelBuilder, radius: Pixels },
}

/// Makes `trigger` open something on a press and close it on the next. It is
/// given its click handler, which only has the keyboard left to answer.
pub(crate) fn opening(
    id: ElementId,
    side: Side,
    trigger: Box<dyn FnOnce(ClickHandler, bool) -> AnyElement>,
    opens: Opens,
    cx: &App,
) -> impl IntoElement + use<> {
    let open_now = is_open(&id, cx);
    let bounds = Rc::new(Cell::new(Bounds::default()));
    let toggle = {
        let bounds = bounds.clone();
        Rc::new(
            move |from_keyboard: bool, window: &mut Window, cx: &mut App| {
                if is_open(&id, cx) {
                    close(window, cx);
                    return;
                }
                let trigger = bounds.get();
                let anchoring = Anchoring::Trigger {
                    trigger,
                    clear: side.clear.as_ref().map_or(trigger, |region| region.0.get()),
                    above: side.above,
                };
                let body = match &opens {
                    Opens::Menu(build) => menu_body(build.clone(), from_keyboard, window, cx),
                    Opens::Panel { build, radius } => Body::Panel {
                        build: build.clone(),
                        radius: *radius,
                        backing: 0.,
                    },
                };
                let toggles = Some(MouseButton::Left);
                open(id.clone(), anchoring, toggles, body, window, cx);
            },
        )
    };
    let on_click: ClickHandler = {
        let toggle = toggle.clone();
        // A press of the pointer has opened it already.
        Box::new(move |event, window, cx| {
            if event.is_keyboard() {
                toggle(true, window, cx);
            }
        })
    };
    TriggerFrame {
        bounds: Some(bounds),
        on_press: Some(Rc::new(move |window, cx| toggle(false, window, cx))),
        ..TriggerFrame::new(trigger(on_click, open_now))
    }
}

/// Makes a right press on `child` open a menu at the pointer.
pub(crate) fn context_target(
    id: ElementId,
    child: AnyElement,
    focus: Option<FocusHandle>,
    menu: MenuBuilder,
) -> impl IntoElement {
    TriggerFrame {
        context: Some(Context {
            owner: id,
            build: menu,
            over: None,
            focus,
        }),
        ..TriggerFrame::new(child)
    }
}

/// Makes a right press on `child` open a menu above it, clear of `region`.
pub(crate) fn context_over(
    id: ElementId,
    child: AnyElement,
    region: Option<FloatRegion>,
    menu: MenuBuilder,
) -> impl IntoElement {
    TriggerFrame {
        context: Some(Context {
            owner: id,
            build: menu,
            over: Some(region),
            focus: None,
        }),
        ..TriggerFrame::new(child)
    }
}

pub(crate) type ClickHandler = Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut App)>;

impl Element for TriggerFrame {
    type RequestLayoutState = ();
    type PrepaintState = Option<Hitbox>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Hitbox> {
        if let Some(cell) = &self.bounds {
            cell.set(bounds);
        }
        let hitbox = (self.on_press.is_some() || self.context.is_some())
            .then(|| window.insert_hitbox(bounds, HitboxBehavior::Normal));
        self.child.prepaint(window, cx);
        hitbox
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        hitbox: &mut Option<Hitbox>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(hitbox) = hitbox.clone() {
            let (on_press, context) = (self.on_press.clone(), self.context.clone());
            let bounds = hitbox.bounds;
            // Registered ahead of the child, so a target nested in it hears the
            // press first.
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble || !hitbox.is_hovered(window) {
                    return;
                }
                match (event.button, &on_press, &context) {
                    (MouseButton::Left, Some(on_press), _) => {
                        cx.stop_propagation();
                        on_press(window, cx);
                    }
                    (MouseButton::Right, _, Some(context)) => {
                        cx.stop_propagation();
                        context.open(hitbox.bounds, Some(event.position), window, cx);
                    }
                    _ => {}
                }
            });
            if let Some(context) = &self.context
                && let Some(focus) = context.focus.clone()
            {
                let context = context.clone();
                window.on_key_event(move |event: &KeyDownEvent, phase, window, cx| {
                    let key = &event.keystroke;
                    let asked = key.key == "menu" || (key.key == "f10" && key.modifiers.shift);
                    if phase == DispatchPhase::Bubble && asked && focus.is_focused(window) {
                        cx.stop_propagation();
                        context.open(bounds, None, window, cx);
                    }
                });
            }
        }
        self.child.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;

    const WINDOW: Size<Pixels> = Size {
        width: px(1000.),
        height: px(700.),
    };

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    fn at(x: f32, y: f32) -> Point<Pixels> {
        point(px(x), px(y))
    }

    #[test]
    fn a_panel_over_the_player_bar_clears_the_bar_and_grows_from_its_button() {
        let bar = rect(8., 628., 984., 64.);
        let button = rect(600., 644., 32., 32.);
        let anchoring = Anchoring::Trigger {
            trigger: button,
            clear: bar,
            above: true,
        };
        let placed = place(anchoring, size(px(200.), px(100.)), px(12.), WINDOW);
        assert_eq!(placed.origin, at(516., 520.));
        assert_eq!(placed.seed, at(100., 100.));
    }

    #[test]
    fn near_the_edge_a_panel_moves_in_but_still_points_at_its_trigger() {
        let button = rect(950., 20., 32., 32.);
        let anchoring = Anchoring::Trigger {
            trigger: button,
            clear: button,
            above: false,
        };
        let placed = place(anchoring, size(px(200.), px(100.)), px(12.), WINDOW);
        assert_eq!(placed.origin, at(792., 60.));
        assert_eq!(placed.seed, at(174., 0.));
    }

    #[test]
    fn a_panel_takes_the_other_side_where_its_own_has_no_room() {
        let low = rect(100., 650., 32., 32.);
        let below = Anchoring::Trigger {
            trigger: low,
            clear: low,
            above: false,
        };
        let placed = place(below, size(px(200.), px(100.)), px(12.), WINDOW);
        assert_eq!(placed.origin.y, px(542.));

        let high = rect(100., 20., 32., 32.);
        let above = Anchoring::Trigger {
            trigger: high,
            clear: high,
            above: true,
        };
        let placed = place(above, size(px(200.), px(100.)), px(12.), WINDOW);
        assert_eq!(placed.origin.y, px(60.));
    }

    #[test]
    fn a_context_menu_turns_to_the_side_with_room() {
        let menu = size(px(200.), px(300.));
        let open = place(Anchoring::Pointer(at(50., 60.)), menu, px(12.), WINDOW);
        assert_eq!((open.origin, open.seed), (at(50., 60.), at(0., 0.)));
        let corner = place(Anchoring::Pointer(at(990., 690.)), menu, px(12.), WINDOW);
        assert_eq!(
            (corner.origin, corner.seed),
            (at(790., 390.), at(200., 300.))
        );
    }
}
