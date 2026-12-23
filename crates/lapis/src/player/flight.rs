//! The way of the cover: from the shell to the page, or from one style of the
//! page to another.

use lapis_store::settings::PageStyle;
use lapis_ui::motion::mix;

use super::{geometry::Rect, grounds::Drive};

/// Where the cover rests: in a style of the page, or in the shell.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rest {
    pub style: Option<PageStyle>,
    pub place: Rect,
    pub radius: f32,
}

/// A cover that is drawn over everything while it travels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Flyer {
    pub at: Rect,
    pub radius: f32,
    /// How wide it is at most, which is the size it is asked for in.
    pub full: f32,
}

/// Who shows the cover right now.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Flight {
    pub flyer: Option<Flyer>,
    /// The picture that fills the page moves by itself.
    pub drive: Option<Drive>,
    /// It is not where it rests in the style it goes to, or in the one before.
    pub is_away: bool,
    pub was_away: bool,
}

impl Flight {
    /// At a part of the way from one place to another.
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
