use std::time::Duration;

use gpui::{
    App, Hsla, IntoElement, Pixels, RenderOnce, TimedTransformation, Transformation, Window, div,
    point, prelude::*, px, size, svg,
};

use crate::icon::LEVEL_BAR;

/// How many milliseconds each bar takes to rise, and its height when paused.
const BARS: [(u64, f32); 4] = [(820, 0.55), (1060, 0.9), (740, 0.4), (960, 0.7)];
const LOW: f32 = 0.28;

/// The small bars that mark the row of the current track. They move during
/// playback and stand still while it is paused. The window animates them itself,
/// so the page is not redrawn.
#[derive(IntoElement)]
pub struct Levels {
    height: Pixels,
    color: Hsla,
    moving: bool,
    bars: usize,
    width: Pixels,
}

impl Levels {
    pub fn new(height: Pixels, color: Hsla, moving: bool) -> Self {
        Self {
            height,
            color,
            moving,
            bars: BARS.len(),
            width: px(2.),
        }
    }

    /// Three thicker bars, for use on top of a cover.
    pub fn three(height: Pixels, color: Hsla, moving: bool) -> Self {
        Self {
            bars: 3,
            width: px(2.5),
            ..Self::new(height, color, moving)
        }
    }
}

impl RenderOnce for Levels {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let height = self.height;
        // Bars are scaled around their center, so shift them down to align their
        // bottom edges.
        let stand = move |level: f32| {
            Transformation::default()
                .with_scaling(size(1., level))
                .with_translation(point(px(0.), height * ((1. - level) / 2.)))
        };
        let (width, color) = (self.width, self.color);
        let moving = self.moving && !cx.reduce_motion();
        div().flex_none().h(height).flex().gap(px(2.)).children(
            BARS.into_iter().take(self.bars).map(move |(rise, rest)| {
                let bar = svg()
                    .path(LEVEL_BAR)
                    .flex_none()
                    .w(width)
                    .h(height)
                    .text_color(color);
                if moving {
                    bar.with_timed_transformation(
                        TimedTransformation::new(Duration::from_millis(rise * 2))
                            // Clipped to its initial bounds, so start at full height.
                            .from(stand(1.))
                            .to(stand(LOW))
                            .with_easing(gpui::Easing::EaseInOut)
                            .alternate()
                            .with_max_fps(30.),
                    )
                } else {
                    bar.with_transformation(stand(rest))
                }
            }),
        )
    }
}
