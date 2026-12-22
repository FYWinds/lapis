use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, ElementId, IntoElement, ParentElement, RenderOnce, Window, div,
    prelude::*,
};

use crate::MenuTrigger;

const GROUP: &str = "unveil";

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// Something to click that says what a click does only under the pointer, over
/// what it shows otherwise: a picture that can be changed.
#[derive(IntoElement)]
pub struct Unveil {
    id: ElementId,
    over: AnyElement,
    under: Vec<AnyElement>,
    held: bool,
    on_click: Option<ClickHandler>,
}

impl Unveil {
    /// `over` has to lay itself over the children.
    pub fn new(id: impl Into<ElementId>, over: impl IntoElement) -> Self {
        Self {
            id: id.into(),
            over: over.into_any_element(),
            under: Vec::new(),
            held: false,
            on_click: None,
        }
    }
}

impl ParentElement for Unveil {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.under.extend(elements);
    }
}

impl MenuTrigger for Unveil {
    fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }

    fn showing(mut self, showing: bool) -> Self {
        self.held = showing;
        self
    }
}

impl RenderOnce for Unveil {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let over = div()
            .absolute()
            .inset_0()
            .when(!self.held, |over| {
                over.invisible().group_hover(GROUP, |style| style.visible())
            })
            .child(self.over);
        div()
            .id(self.id)
            .group(GROUP)
            .relative()
            .cursor_pointer()
            .when_some(self.on_click, |it, on_click| {
                it.on_click(move |event, window, cx| on_click(event, window, cx))
            })
            .children(self.under)
            .child(over)
    }
}
