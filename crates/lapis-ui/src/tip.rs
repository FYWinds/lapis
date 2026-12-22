use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, ElementId, IntoElement, RenderOnce, SharedString, Window, canvas, div,
    prelude::*,
};

use crate::floating;

/// Something that explains itself when the pointer rests on it. For what is no
/// button: those have tooltips of their own.
#[derive(IntoElement)]
pub struct Tipped {
    id: ElementId,
    text: SharedString,
    child: AnyElement,
}

pub fn tipped(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    child: impl IntoElement,
) -> Tipped {
    Tipped {
        id: id.into(),
        text: text.into(),
        child: child.into_any_element(),
    }
}

impl RenderOnce for Tipped {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let bounds = Rc::new(Cell::new(Bounds::default()));
        let (id, text, at) = (self.id.clone(), self.text, bounds.clone());
        let (same, now, own) = (id.clone(), text.clone(), id.clone());
        let correct = canvas(
            move |at, window, cx| floating::correct_tip(&same, at, &now, window, cx),
            |_, (), _, _| {},
        );
        let anchor = div()
            .id(self.id)
            .flex_none()
            .on_hover(move |hovered, window, cx| {
                floating::hover_tip(&id, at.get(), &text, *hovered, window, cx);
            })
            .relative()
            .child(self.child)
            .child(correct.absolute().inset_0());
        floating::measured_with_tip(anchor, bounds, Some(own))
    }
}
