use std::sync::Arc;

use gpui::{
    AnyElement, App, FontWeight, ImageSource, IntoElement, ObjectFit, Pixels, RenderImage,
    RenderOnce, SharedString, Window, div, img, linear_color_stop, linear_gradient, prelude::*, px,
    white,
};

use crate::measure::text_width;
use crate::palette::seed_colors;
use crate::{ActiveTheme, Icon, IconName};

/// The cover of a track, album or playlist, or its fallback.
#[derive(Clone, Debug, Default)]
pub enum CoverArt {
    /// Still loading: a plain background.
    #[default]
    Loading,
    /// For items without a cover: a gradient that depends only on the seed.
    Seed(u64),
    /// For items without a cover: an icon for the item type on a neutral
    /// background.
    Sign(IconName),
    /// A decoded image. It should have the size it is drawn at, because
    /// downscaling is not smoothed.
    Picture {
        image: Arc<RenderImage>,
        /// Identifies the picture. It is the same for every size of it.
        of: u64,
    },
}

impl CoverArt {
    /// Whether both show the same picture, possibly in different sizes.
    pub fn is(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Loading, Self::Loading) => true,
            (Self::Seed(one), Self::Seed(other)) => one == other,
            (Self::Sign(one), Self::Sign(other)) => one == other,
            (Self::Picture { of: one, .. }, Self::Picture { of: other, .. }) => one == other,
            _ => false,
        }
    }
}

impl From<u64> for CoverArt {
    fn from(seed: u64) -> Self {
        Self::Seed(seed)
    }
}

/// Square artwork. Children are drawn on top of it.
#[derive(IntoElement)]
pub struct Cover {
    art: CoverArt,
    size: Pixels,
    radius: Option<Pixels>,
    strip: Option<(Pixels, bool)>,
    children: Vec<AnyElement>,
}

impl Cover {
    pub fn new(art: impl Into<CoverArt>, size: Pixels) -> Self {
        Self {
            art: art.into(),
            size,
            radius: None,
            strip: None,
            children: Vec::new(),
        }
    }

    pub fn radius(mut self, radius: Pixels) -> Self {
        self.radius = Some(radius);
        self
    }

    /// Shows only a strip of this width from the middle of the cover. With
    /// `joined` the right corners are square, for content attached there.
    pub fn strip(mut self, width: Pixels, joined: bool) -> Self {
        self.strip = Some((width, joined));
        self
    }
}

impl ParentElement for Cover {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Cover {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let radius = self.radius.unwrap_or(theme.radius_sm);
        let (width, joined) = self.strip.unwrap_or((self.size, false));
        let end = if joined { px(0.) } else { radius };
        let cover = div()
            .relative()
            .flex_none()
            .h(self.size)
            .w(width)
            .rounded_l(radius)
            .rounded_r(end)
            .flex()
            .items_center()
            .justify_center();
        let cover = match self.art {
            CoverArt::Loading => cover.bg(theme.ink(0.07)),
            CoverArt::Seed(seed) => {
                let (from, to) = seed_colors(seed);
                cover
                    .bg(linear_gradient(
                        145.,
                        linear_color_stop(from, 0.),
                        linear_color_stop(to, 1.),
                    ))
                    .child(
                        Icon::new(IconName::Disc)
                            .size(self.size * 0.42)
                            .color(white().opacity(0.5)),
                    )
            }
            CoverArt::Sign(icon) => cover.bg(theme.ink(0.07)).child(
                Icon::new(icon)
                    .size((self.size * 0.34).clamp(px(14.), px(56.)))
                    .color(theme.text_tertiary),
            ),
            CoverArt::Picture { image, .. } => cover
                .child(
                    img(ImageSource::Render(image))
                        .size_full()
                        .rounded_l(radius)
                        .rounded_r(end)
                        .object_fit(ObjectFit::Cover),
                )
                // Keeps a white cover visible on a light page.
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded_l(radius)
                        .rounded_r(end)
                        .border_1()
                        .border_color(theme.border),
                ),
        };
        cover.children(self.children)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BadgeTone {
    #[default]
    Neutral,
    /// Only an outline, for labels that appear on nearly every row.
    Line,
    Accent,
    /// For audio quality marks.
    Gold,
}

/// A very short label attached to something, such as the quality of a stream.
#[derive(IntoElement, Clone)]
pub struct Badge {
    label: SharedString,
    tone: BadgeTone,
    small: bool,
    gives_way: bool,
}

impl Badge {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            tone: BadgeTone::default(),
            small: false,
            gives_way: false,
        }
    }

    /// Allows truncating the label when space is short, for text of any length.
    pub fn gives_way(mut self) -> Self {
        self.gives_way = true;
        self
    }

    /// For the second line of a list row.
    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }

    pub fn tone(mut self, tone: BadgeTone) -> Self {
        self.tone = tone;
        self
    }

    /// The width the badge takes up in a line.
    pub(crate) fn width(&self, window: &Window, cx: &App) -> f32 {
        let (size, sides) = if self.small { (9.5, 8.) } else { (10., 10.) };
        let line = if self.tone == BadgeTone::Line { 2. } else { 0. };
        let text = self.label.clone();
        let text = text_width(text, px(size), FontWeight::SEMIBOLD, window, cx);
        text.as_f32() + sides + line
    }
}

impl RenderOnce for Badge {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let ink = match self.tone {
            BadgeTone::Neutral => theme.text_secondary,
            BadgeTone::Line => theme.text_tertiary,
            BadgeTone::Accent => theme.accent,
            BadgeTone::Gold => theme.gold,
        };
        let label = if self.gives_way {
            div().min_w_0().truncate().child(self.label)
        } else {
            div().child(self.label)
        };
        div()
            .map(|badge| {
                if self.gives_way {
                    badge.min_w_0()
                } else {
                    badge.flex_none()
                }
            })
            .h(px(if self.small { 14. } else { 16. }))
            .px(px(if self.small { 4. } else { 5. }))
            .flex()
            .items_center()
            .rounded(theme.radius_xs)
            .map(|badge| match self.tone {
                BadgeTone::Line => badge.border_1().border_color(theme.border_strong),
                BadgeTone::Neutral => badge.bg(theme.ink(0.08)),
                BadgeTone::Accent | BadgeTone::Gold => badge.bg(ink.opacity(0.14)),
            })
            .whitespace_nowrap()
            .text_size(px(if self.small { 9.5 } else { 10. }))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(ink)
            .child(label)
    }
}
