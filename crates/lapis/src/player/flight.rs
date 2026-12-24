//! The animation of the cover from the shell to the page, or from one page
//! style to another.

use lapis_store::settings::PageStyle;
use lapis_ui::motion::mix;

use super::{geometry::Rect, grounds::Drive};

/// The resting place of the cover in a page style, or in the shell if `style`
/// is `None`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rest {
    pub style: Option<PageStyle>,
    pub place: Rect,
    pub radius: f32,
}

/// A cover that is drawn above everything else while it moves.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Flyer {
    pub at: Rect,
    pub radius: f32,
    /// The largest width it reaches, used as the size to load the cover in.
    pub full: f32,
}

/// Which part of the page draws the cover during an animation.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Flight {
    pub flyer: Option<Flyer>,
    /// Set if the full-page picture itself is animated.
    pub drive: Option<Drive>,
    /// Whether the new style hides its own cover. `was_away` is the same for
    /// the previous style.
    pub is_away: bool,
    pub was_away: bool,
}

impl Flight {
    /// Returns the state at `part` of the way, from 0 to 1.
    pub fn new(from: Rest, to: Rest, part: f32) -> Self {
        let at = from.place.toward(to.place, part);
        let drive = |picture: f32, over: f32, softness: f32| {
            Some(Drive {
                place: at,
                picture,
                over,
                feather: 0.24 * softness,
            })
        };
        match (from.style, to.style) {
            (None, Some(PageStyle::Cover)) => Self {
                drive: drive(1., 1., 1. - part),
                is_away: true,
                ..Self::default()
            },
            (Some(_), Some(PageStyle::Cover)) => {
                let seen = (part / 0.2).min(1.);
                Self {
                    drive: drive(seen, part, 1. - part),
                    was_away: seen >= 1.,
                    ..Self::default()
                }
            }
            (Some(PageStyle::Cover), _) => Self {
                drive: drive(1., 1. - part, part),
                is_away: part < 0.75,
                ..Self::default()
            },
            _ => Self {
                flyer: Some(Flyer {
                    at,
                    radius: mix(from.radius, to.radius, part),
                    full: match from.style {
                        Some(_) => to.place.width.max(from.place.width),
                        None => to.place.width,
                    },
                }),
                is_away: true,
                was_away: from.style.is_some(),
                ..Self::default()
            },
        }
    }
}
