//! Draws what is open in a window, and what is on its way out.

use std::cell::Cell;
use std::panic::Location;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, DispatchPhase, Effect, Element, ElementId,
    GlobalElementId, InspectorElementId, IntoElement, KeyDownEvent, LayoutId, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, Point, Position, RenderOnce, ScrollEvent, Size, Style,
    Window, canvas, deferred, div, prelude::*, px,
};
use gpui_base::{Easing, FocusTrapElement as _, POPUP_PRIORITY};

use super::place::{Anchoring, FloatRoom, WINDOW_MARGIN, place};
use super::tip::{draw_tip, hide_tip};
use super::{Body, Float, Floats, GROW, close, floats, grown, growth, open_in, settle, shown_in};
use crate::inert::inert;
use crate::menu::{Outcome, menu_panel};
use crate::{ActiveTheme, Glass, focus, motion};

/// Above dialogs and the popups of gpui-base.
const PRIORITY: usize = POPUP_PRIORITY + 1;
/// How small a submenu is when it starts to grow. It comes out beside a menu
/// that is there already.
const SUBMENU_SEED: f32 = 0.9;
const LEAVE: Duration = Duration::from_millis(200);

/// Which presses close what is open. They reach what they land on all the same.
struct Dismiss {
    /// The trigger, and the button that is for it to answer.
    except: Option<(MouseButton, Bounds<Pixels>)>,
    /// Where the submenu is.
    submenu: Rc<Cell<Bounds<Pixels>>>,
}

/// Lays its child out on its own, puts it where it belongs and grows it from
/// there. It takes no room itself.
pub(super) struct Growing {
    child: AnyElement,
    anchoring: Anchoring,
    radius: Pixels,
    effect: Effect,
    dismiss: Option<Dismiss>,
    room: Option<FloatRoom>,
    /// Receives where it is.
    placed: Rc<Cell<Bounds<Pixels>>>,
}

impl Growing {
    pub fn new(
        child: impl IntoElement,
        anchoring: Anchoring,
        glass: Glass,
        room: Option<&FloatRoom>,
        theme: &crate::Theme,
        (opacity, scale): (f32, f32),
    ) -> Self {
        let (child, effect) = made(child, glass, room, theme);
        Self {
            child: child.into_any_element(),
            anchoring,
            radius: glass.radius(),
            effect: effect.opacity(opacity).scale(scale),
            dismiss: None,
            room: room.cloned(),
            placed: Rc::default(),
        }
    }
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
            room.take(bounds);
        }
        self.effect = self.effect.origin(placed.seed.x, placed.seed.y);
        let child = &mut self.child;
        window.prepaint_effect(bounds, &self.effect, |window| {
            child.prepaint_at(bounds.origin, window, cx);
        });
        self.placed.set(bounds);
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
    glass: Glass,
    room: Option<&FloatRoom>,
    theme: &crate::Theme,
) -> (gpui::Div, Effect) {
    let content = div().child(content);
    if room.is_none() {
        return (content, glass.effect(theme));
    }
    let solid = content
        .rounded(glass.radius())
        .bg(theme.floating)
        .border_1()
        .border_color(theme.border_strong)
        .shadow(theme.shadow_floating());
    (solid, Effect::new())
}

/// What a float shows, and what belongs around it.
struct Content {
    root: AnyElement,
    submenu: Option<OpenSubmenu>,
    glass: Glass,
    anchoring: Anchoring,
    generation: usize,
}

/// The submenu that is open.
pub(crate) struct OpenSubmenu {
    /// Where the item is that it belongs to.
    pub item: Bounds<Pixels>,
    pub panel: AnyElement,
    pub opened: Instant,
}

/// Builds what `float` of this window shows.
fn content(
    float: fn(&Floats) -> Option<&Float>,
    is_live: bool,
    room: Option<&FloatRoom>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Content> {
    let float = float(shown_in(window, cx)?)?;
    let (anchoring, generation) = (float.anchoring, float.generation);
    let (root, submenu, glass) = match &float.body {
        Body::Menu { state, .. } => {
            let height = match room {
                Some(room) => room.area().size.height,
                None => window.viewport_size().height,
            };
            let max_height = height - px(WINDOW_MARGIN * 2.);
            let (root, submenu) = menu_panel(state, is_live, max_height, cx);
            (root, submenu, Glass::small(cx.theme().radius_lg))
        }
        Body::Panel { build, glass } => {
            let (build, glass) = (build.clone(), *glass);
            (build(window, cx), None, glass)
        }
    };
    Some(Content {
        root,
        submenu,
        glass,
        anchoring,
        generation,
    })
}

/// A panel of glass in the interface's type, to be grown by [`Growing`].
fn frame(content: AnyElement, cx: &App) -> gpui::Stateful<gpui::Div> {
    let theme = cx.theme();
    div()
        .id("panel")
        .relative()
        .font(theme.font())
        .text_size(theme.text_body)
        .text_color(theme.text)
        .occlude()
        .child(content)
}

fn on_key(event: &KeyDownEvent, window: &mut Window, cx: &mut App) {
    let keystroke = &event.keystroke;
    if keystroke.modifiers.modified() {
        return;
    }
    let key = keystroke.key.as_str();
    let outcome = match floats(window, cx).open.as_mut() {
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
    let content = content(Floats::open, true, room, window, cx)?;
    let open = open_in(window, cx)?;
    let (focus, opened, toggles) = (open.focus.clone(), open.opened, open.toggles);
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
    let size = growth(age(opened));
    let submenu_age = content.submenu.as_ref().map(|submenu| age(submenu.opened));
    let (theme, glass, anchoring) = (cx.theme(), content.glass, content.anchoring);
    let panel = frame(content.root, cx)
        .key_context(focus::MENU)
        .on_key_down(on_key)
        // Keeps Tab from moving focus out of what is open.
        .focus_trap("float", &focus);
    let submenu = content.submenu.map(|submenu| {
        let size = grown(SUBMENU_SEED, submenu_age.unwrap_or(GROW));
        let panel = frame(submenu.panel, cx);
        let beside = Anchoring::Beside(submenu.item);
        Growing::new(panel, beside, glass, room, theme, size)
    });
    let mut panel = Growing::new(panel, anchoring, glass, room, theme, size);
    panel.dismiss = Some(Dismiss {
        except: match (anchoring, toggles) {
            (Anchoring::Trigger { trigger, .. }, Some(button)) => Some((button, trigger)),
            _ => None,
        },
        submenu: (submenu.as_ref()).map_or_else(Rc::default, |submenu| submenu.placed.clone()),
    });
    Some(layered(content.generation, panel, submenu))
}

/// The float that was closed last, until it is gone.
fn draw_leaving(room: Option<&FloatRoom>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let leaving = shown_in(window, cx)?.leaving.as_ref()?;
    let (since, size) = (leaving.since, leaving.size);
    let progress = motion::since(since, LEAVE, Easing::EaseOut, window, cx);
    if progress >= 1. {
        floats(window, cx).leaving = None;
        return None;
    }
    let content = content(Floats::leaving, false, room, window, cx)?;
    let gone = |(opacity, scale): (f32, f32)| {
        let end = scale.min(0.9);
        (opacity * (1. - progress), scale + (end - scale) * progress)
    };
    let (theme, glass) = (cx.theme(), content.glass);
    let panel = frame(content.root, cx);
    let panel = Growing::new(panel, content.anchoring, glass, room, theme, gone(size));
    let submenu = content.submenu.map(|submenu| {
        let size = grown(SUBMENU_SEED, since.duration_since(submenu.opened));
        let panel = frame(submenu.panel, cx);
        let beside = Anchoring::Beside(submenu.item);
        Growing::new(panel, beside, glass, room, theme, gone(size))
    });
    Some(layered(content.generation, panel, submenu))
}

/// Both under a name of their own, so that nothing of them is taken for that of
/// the next one.
fn layered(generation: usize, panel: Growing, submenu: Option<Growing>) -> AnyElement {
    div()
        .id(("float", generation))
        .child(panel)
        .children(submenu)
        .into_any_element()
}

impl RenderOnce for FloatLayer {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        floats(window, cx).view = Some(window.current_view());
        let room = self.room.as_ref();
        if let Some(room) = room {
            room.clear();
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
                    let tip = shown_in(window, cx).and_then(|floats| floats.tip.as_ref());
                    let is_left = tip.is_some_and(|tip| tip.is_left(event.position));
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
        let leaving = leaving.map(|leaving| inert(leaving, true));
        layer.child(
            deferred(div().children(leaving).children(open).children(tip)).with_priority(PRIORITY),
        )
    }
}
