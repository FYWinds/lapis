//! A floating panel with any content, attached to a trigger. The trigger
//! toggles it; a press outside of it or `Esc` closes it, and the press still
//! reaches what is there.

use std::rc::Rc;

use gpui::{AnyElement, App, ElementId, IntoElement, Pixels, RenderOnce, Window};

use crate::floating::{self, ClickHandler, FloatRegion, Opens, PanelBuilder, Side};
use crate::{ActiveTheme, ComponentMeta, ComponentUse, MenuTrigger, component_meta};

static META: ComponentMeta = component_meta!("Popover");

/// Closes the popover whose content it was given to.
#[derive(Clone, Copy)]
pub struct PopoverHandle(());

impl PopoverHandle {
    pub fn close(&self, window: &mut Window, cx: &mut App) {
        floating::close(window, cx);
    }
}

/// A trigger that opens a panel of glass, centred on it, below it or above it.
/// The trigger looks pressed while the panel is open.
#[derive(IntoElement)]
pub struct Popover {
    id: ElementId,
    trigger: Box<dyn FnOnce(ClickHandler, bool) -> AnyElement>,
    content: PanelBuilder,
    side: Side,
    radius: Option<Pixels>,
    usage: ComponentUse,
}

impl Popover {
    /// `content` builds what the panel shows, every frame while it is open. It
    /// is kept from when the panel opened, so read what changes from entities
    /// inside of it, and give it the padding it needs.
    #[track_caller]
    pub fn new<E: IntoElement>(
        id: impl Into<ElementId>,
        trigger: impl MenuTrigger,
        content: impl Fn(&PopoverHandle, &mut Window, &mut App) -> E + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            trigger: Box::new(move |on_click, open| {
                trigger.showing(open).on_click(on_click).into_any_element()
            }),
            content: Rc::new(move |window, cx| {
                content(&PopoverHandle(()), window, cx).into_any_element()
            }),
            side: Side::default(),
            radius: None,
            usage: ComponentUse::new(&META),
        }
    }

    /// Opens above the trigger instead of below it.
    pub fn above(mut self) -> Self {
        self.side.above = true;
        self
    }

    /// Opens above this whole region, which the trigger is part of.
    pub fn over(mut self, region: &FloatRegion) -> Self {
        self.side = Side {
            above: true,
            clear: Some(region.clone()),
        };
        self
    }

    /// The panel's corners; those of a menu unless set.
    pub fn radius(mut self, radius: Pixels) -> Self {
        self.radius = Some(radius);
        self
    }
}

impl RenderOnce for Popover {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let open = floating::is_open(&self.id, window, cx);
        let radius = self.radius.unwrap_or(cx.theme().radius_lg);
        let opens = Opens::Panel {
            build: self.content,
            radius,
        };
        let trigger = floating::opening(self.id, self.side, self.trigger, opens, window, cx);
        self.usage.props(|| format!("open={open}")).tag(trigger)
    }
}
