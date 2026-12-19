use gpui::{
    App, FontWeight, Hsla, IntoElement, Pixels, RenderOnce, SharedString, Window, div, hsla,
    linear_color_stop, linear_gradient, prelude::*, px, white,
};

use crate::{ActiveTheme, Icon, IconName};

/// The two colours a seed stands for. The same seed always gives the same pair.
fn colors(seed: u64) -> (Hsla, Hsla) {
    // The golden angle spreads consecutive seeds around the colour wheel.
    let hue = (seed as f32 * 137.508).rem_euclid(360.) / 360.;
    (
        hsla(hue, 0.46, 0.52, 1.),
        hsla((hue + 0.10).fract(), 0.52, 0.26, 1.),
    )
}

/// The square artwork of a track, album or playlist. Until there are images
/// it is a gradient derived from a seed.
#[derive(IntoElement)]
pub struct Cover {
    seed: u64,
    size: Pixels,
    radius: Option<Pixels>,
}

impl Cover {
    pub fn new(seed: u64, size: Pixels) -> Self {
        Self {
            seed,
            size,
            radius: None,
        }
    }

    pub fn radius(mut self, radius: Pixels) -> Self {
        self.radius = Some(radius);
        self
    }
}

impl RenderOnce for Cover {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (from, to) = colors(self.seed);
        div()
            .flex_none()
            .size(self.size)
            .rounded(self.radius.unwrap_or(cx.theme().radius_sm))
            .bg(linear_gradient(
                145.,
                linear_color_stop(from, 0.),
                linear_color_stop(to, 1.),
            ))
            .flex()
            .items_center()
            .justify_center()
            .child(
                Icon::new(IconName::Disc)
                    .size(self.size * 0.42)
                    .color(white().opacity(0.5)),
            )
    }
}

/// How a [`Badge`] is coloured.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BadgeTone {
    #[default]
    Neutral,
    Accent,
    /// For audio quality marks.
    Gold,
}

/// A very short label attached to something, such as the quality of a stream.
#[derive(IntoElement)]
pub struct Badge {
    label: SharedString,
    tone: BadgeTone,
}

impl Badge {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            tone: BadgeTone::default(),
        }
    }

    pub fn tone(mut self, tone: BadgeTone) -> Self {
        self.tone = tone;
        self
    }
}

impl RenderOnce for Badge {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let ink = match self.tone {
            BadgeTone::Neutral => theme.text_secondary,
            BadgeTone::Accent => theme.accent,
            BadgeTone::Gold => hsla(42. / 360., 0.85, 0.62, 1.),
        };
        div()
            .flex_none()
            .h(px(16.))
            .px(px(5.))
            .flex()
            .items_center()
            .rounded(theme.radius_xs)
            .bg(ink.opacity(0.14))
            .text_size(px(10.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(ink)
            .child(self.label)
    }
}
