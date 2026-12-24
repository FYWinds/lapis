use std::time::Duration;

use gpui::{
    App, Hsla, IntoElement, Pixels, RenderOnce, TimedTransformation, Transformation, Window, div,
    prelude::*, svg,
};

use crate::IconName;

/// A rotating indicator for something that is loading.
#[derive(IntoElement)]
pub struct Spinner {
    size: Pixels,
    color: Hsla,
}

impl Spinner {
    pub fn new(size: Pixels, color: Hsla) -> Self {
        Self { size, color }
    }
}

impl RenderOnce for Spinner {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let arc = svg()
            .path(IconName::Spinner.path())
            .flex_none()
            .size(self.size)
            .text_color(self.color);
        div()
            .relative()
            .flex_none()
            .size(self.size)
            .child(
                div()
                    .absolute()
                    .inset(self.size / 12.)
                    .rounded_full()
                    .border_2()
                    .border_color(self.color.opacity(0.3)),
            )
            .child(if cx.reduce_motion() {
                arc
            } else {
                arc.with_timed_transformation(TimedTransformation::rotation(
                    Duration::from_millis(800),
                    Transformation::default(),
                ))
            })
    }
}
