use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, ElementId, IntoElement, ParentElement, Pixels, RenderOnce, Window,
    div, prelude::*, px,
};

use crate::MenuTrigger;
use crate::focus::{focus_of, is_reached};
use crate::press::Manner;

const GROUP: &str = "unveil";

/// Something to click that says what a click does only under the pointer, over
/// what it shows otherwise: a picture that can be changed.
#[derive(IntoElement)]
pub struct Unveil {
    id: ElementId,
    over: AnyElement,
    under: Vec<AnyElement>,
    radius: Pixels,
    manner: Manner,
}

impl Unveil {
    /// `over` has to lay itself over the children.
    pub fn new(id: impl Into<ElementId>, over: impl IntoElement) -> Self {
        Self {
            id: id.into(),
            over: over.into_any_element(),
            under: Vec::new(),
            radius: px(0.),
            manner: Manner::default(),
        }
    }

    /// Of the corners of what it shows.
    pub fn radius(mut self, radius: Pixels) -> Self {
        self.radius = radius;
        self
    }
}

impl ParentElement for Unveil {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.under.extend(elements);
    }
}

impl MenuTrigger for Unveil {
    fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.manner.on_click = Some(Rc::new(handler));
        self
    }

    fn showing(mut self, showing: bool) -> Self {
        self.manner.held = showing;
        self
    }
}

impl RenderOnce for Unveil {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = focus_of(&self.id, window, cx);
        let is_out = self.manner.held || is_reached(&focus, window);
        let over = div()
            .absolute()
            .inset_0()
            .when(!is_out, |over| {
                over.invisible().group_hover(GROUP, |style| style.visible())
            })
            .child(self.over);
        let button = gpui_base::Button::new(self.id.clone())
            .group(GROUP)
            .cursor_pointer()
            .children(self.under)
            .child(over);
        self.manner
            .apply(&self.id, button, None, self.radius, window, cx)
    }
}
