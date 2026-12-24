//! Elements that open a float: triggers, and context menu targets.

use std::cell::Cell;
use std::panic::Location;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, DispatchPhase, Element, ElementId, FocusHandle, GlobalElementId,
    Hitbox, HitboxBehavior, InspectorElementId, IntoElement, KeyDownEvent, LayoutId, MouseButton,
    MouseDownEvent, Pixels, Point, Window,
};

use super::place::{Anchoring, FloatRegion, Side};
use super::tip::follow_tip;
use super::{
    Body, Handler, MenuBuilder, Owner, PanelBuilder, close, is_open, menu_body, open, open_in,
    with_offered,
};
use crate::Glass;

/// The path of the element `id`. Call while drawing it.
fn path_of(id: ElementId, window: &mut Window) -> GlobalElementId {
    window.with_global_id(id, |path, _| path.clone())
}

fn has_opened(owner: &GlobalElementId, window: &Window, cx: &App) -> bool {
    open_in(window, cx)
        .is_some_and(|open| matches!(&open.owner, Owner::Element(path) if path == owner))
}

/// The context menu of an element.
#[derive(Clone)]
struct Context {
    owner: GlobalElementId,
    build: MenuBuilder,
    /// Opens on this side of the child instead of at the pointer.
    side: Option<Side>,
    /// While this is focused, the menu key opens the menu too.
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
        let build = with_offered(self.build.clone(), window, cx);
        let toggles = self.side.as_ref().map(|_| MouseButton::Right);
        if toggles.is_some() && has_opened(&self.owner, window, cx) {
            return close(window, cx);
        }
        let body = menu_body(build, at.is_none(), window, cx);
        let anchoring = match &self.side {
            None => Anchoring::Pointer(at.unwrap_or(child.bottom_left())),
            Some(side) => Anchoring::beside(child, side),
        };
        let owner = Owner::Element(self.owner.clone());
        open(owner, anchoring, toggles, body, window, cx).focus(window, cx);
    }
}

/// Adds trigger behavior to its child without changing the layout.
struct TriggerFrame {
    child: AnyElement,
    /// Set to the child's bounds after layout.
    bounds: Option<Rc<Cell<Bounds<Pixels>>>>,
    /// The id of the child's tooltip, which moves with the child.
    tip: Option<ElementId>,
    /// Called on a left press over the child.
    on_press: Option<Handler>,
    /// The menu that a right press over the child opens.
    context: Option<Context>,
}

impl TriggerFrame {
    fn new(child: AnyElement) -> Self {
        Self {
            child,
            bounds: None,
            tip: None,
            on_press: None,
            context: None,
        }
    }
}

/// Wraps `child` and writes its bounds to `bounds`.
pub(crate) fn measured(
    child: impl IntoElement,
    bounds: Rc<Cell<Bounds<Pixels>>>,
) -> impl IntoElement {
    measured_with_tip(child, bounds, None)
}

/// Like [`measured`], for an element with a tooltip whose id is `tip`.
pub(crate) fn measured_with_tip(
    child: impl IntoElement,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    tip: Option<ElementId>,
) -> impl IntoElement {
    TriggerFrame {
        bounds: Some(bounds),
        tip,
        ..TriggerFrame::new(child.into_any_element())
    }
}

/// What a trigger opens.
pub(crate) enum Opens {
    Menu(MenuBuilder),
    Panel { build: PanelBuilder, radius: Pixels },
}

/// Makes `trigger` open something on a press and close it on the next one. The
/// click handler passed to `trigger` only reacts to the keyboard, since mouse
/// presses are handled here.
pub(crate) fn opening(
    id: ElementId,
    side: Side,
    trigger: Box<dyn FnOnce(ClickHandler, bool) -> AnyElement>,
    opens: Opens,
    window: &mut Window,
    cx: &App,
) -> impl IntoElement + use<> {
    let open_now = is_open(&id, window, cx);
    let owner = path_of(id, window);
    let bounds = Rc::new(Cell::new(Bounds::default()));
    let toggle = {
        let bounds = bounds.clone();
        Rc::new(
            move |from_keyboard: bool, window: &mut Window, cx: &mut App| {
                if has_opened(&owner, window, cx) {
                    close(window, cx);
                    return;
                }
                let anchoring = Anchoring::beside(bounds.get(), &side);
                let body = match &opens {
                    Opens::Menu(build) => menu_body(build.clone(), from_keyboard, window, cx),
                    Opens::Panel { build, radius } => Body::Panel {
                        build: build.clone(),
                        glass: Glass::small(*radius),
                    },
                };
                let toggles = Some(MouseButton::Left);
                let owner = Owner::Element(owner.clone());
                open(owner, anchoring, toggles, body, window, cx).focus(window, cx);
            },
        )
    };
    let on_click: ClickHandler = {
        let toggle = toggle.clone();
        // The mouse press has already opened it.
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
    window: &mut Window,
) -> impl IntoElement + use<> {
    TriggerFrame {
        context: Some(Context {
            owner: path_of(id, window),
            build: menu,
            side: None,
            focus,
        }),
        ..TriggerFrame::new(child)
    }
}

/// Makes a right press on `child` open a menu above it and above `region`.
pub(crate) fn context_over(
    id: ElementId,
    child: AnyElement,
    region: Option<FloatRegion>,
    menu: MenuBuilder,
    window: &mut Window,
) -> impl IntoElement + use<> {
    TriggerFrame {
        context: Some(Context {
            owner: path_of(id, window),
            build: menu,
            side: Some(Side {
                above: true,
                clear: region,
            }),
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
        if let Some(id) = &self.tip {
            follow_tip(id, bounds, window, cx);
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
            // Registered before the child, so that a nested target receives the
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
