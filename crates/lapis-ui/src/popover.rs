//! A floating panel with any content, attached to a trigger. gpui-base owns
//! the behaviour: the trigger toggles it, a press outside it or `Esc` closes
//! it, and focus moves into it and back.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, ElementId, IntoElement, RenderOnce, WeakEntity, Window, prelude::*, px,
};
use gpui_base::PopoverState;

use crate::menu::{SLIDE, TRIGGER_GAP, appear, pressed_frame, surface};
use crate::{ActiveTheme, ComponentMeta, ComponentUse, MenuTrigger, PanelAlign, component_meta};

static META: ComponentMeta = component_meta!("Popover");

/// Distance gpui-base keeps between a popup and the window edge.
const WINDOW_MARGIN: f32 = 8.;

type Content = Box<dyn FnOnce(&PopoverHandle, &mut Window, &mut App) -> AnyElement>;

/// Closes the popover whose content it was given to.
#[derive(Clone)]
pub struct PopoverHandle(WeakEntity<PopoverState>);

impl PopoverHandle {
    pub fn close(&self, window: &mut Window, cx: &mut App) {
        if let Some(state) = self.0.upgrade() {
            state.update(cx, |state, cx| state.dismiss(window, cx));
            window.refresh();
        }
    }
}

/// A trigger that opens a floating panel below it, or above it. The trigger
/// looks pressed while the panel is open.
#[derive(IntoElement)]
pub struct Popover {
    id: ElementId,
    trigger: Box<dyn FnOnce(bool) -> AnyElement>,
    content: Content,
    align: PanelAlign,
    above: bool,
    usage: ComponentUse,
}

impl Popover {
    /// `content` builds what the panel shows, every frame while it is open.
    #[track_caller]
    pub fn new<E: IntoElement>(
        id: impl Into<ElementId>,
        trigger: impl MenuTrigger,
        content: impl FnOnce(&PopoverHandle, &mut Window, &mut App) -> E + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            trigger: Box::new(move |open| trigger.showing(open).into_any_element()),
            content: Box::new(move |handle, window, cx| {
                content(handle, window, cx).into_any_element()
            }),
            align: PanelAlign::default(),
            above: false,
            usage: ComponentUse::new(&META),
        }
    }

    /// Which edge of the trigger the panel lines up with; the start edge
    /// unless set.
    pub fn align(mut self, align: PanelAlign) -> Self {
        self.align = align;
        self
    }

    /// Opens above the trigger instead of below it.
    pub fn above(mut self) -> Self {
        self.above = true;
        self
    }
}
impl RenderOnce for Popover {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (align, preferred) = (self.align, self.above);
        // The side the open panel takes, decided on its first frame: the other
        // side if the panel does not fit on the preferred one and has more room
        // there. gpui-base only keeps it inside the window, over the trigger.
        let side = window
            .use_keyed_state((self.id.clone(), "side"), cx, |_, _| {
                Rc::new(Cell::new(None::<bool>))
            })
            .read(cx)
            .clone();
        let above = side.get().unwrap_or(preferred);
        let viewport = window.viewport_size().height;
        let trigger = self.trigger;
        let content = self.content;
        let appearance = ElementId::from((self.id.clone(), "appear"));
        // The panel slides in from the side of its trigger.
        let slide = if above { SLIDE } else { -SLIDE };

        let popover = gpui_base::Popover::new(self.id)
            .anchor(align.panel_corner(above))
            .offset(px(TRIGGER_GAP))
            .on_position({
                let side = side.clone();
                move |position, trigger| {
                    if side.get().is_some() {
                        return;
                    }
                    let reserve = px(TRIGGER_GAP + WINDOW_MARGIN);
                    let below = viewport - trigger.bottom() - reserve;
                    let over = trigger.top() - reserve;
                    let (room, other) = if preferred {
                        (over, below)
                    } else {
                        (below, over)
                    };
                    let flip = position.bounds.size.height > room && other > room;
                    side.set(Some(preferred != flip));
                }
            })
            .trigger_with({
                let side = side.clone();
                move |open, _, _| {
                    if !open {
                        side.set(None);
                    }
                    pressed_frame(trigger(open), open).into_any_element()
                }
            })
            .content(move |_, window, cx| {
                if side.get().is_none() {
                    // This frame decides the side; the next one is drawn on it.
                    window.request_animation_frame();
                }
                let handle = PopoverHandle(cx.entity().downgrade());
                let shown = appear(appearance, window, cx);
                let body = content(&handle, window, cx);
                surface(cx.theme())
                    .p(px(12.))
                    .opacity(shown)
                    .relative()
                    .top(px(slide * (1. - shown)))
                    .child(body)
            });
        self.usage
            .props(|| format!("align={align:?} above={above}"))
            .tag(popover)
    }
}
