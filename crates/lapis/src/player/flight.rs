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

#[cfg(test)]
mod tests {
    use super::*;

    fn rest(style: Option<PageStyle>, width: f32) -> Rest {
        Rest {
            style,
            place: Rect::new(width, 0., width, width),
            radius: width / 10.,
        }
    }

    #[test]
    fn the_cover_is_shown_once_all_of_the_way() {
        let ends = [
            None,
            Some(PageStyle::Split),
            Some(PageStyle::Lyrics),
            Some(PageStyle::Cover),
        ];
        for from in ends {
            for to in ends[1..].iter().filter(|to| **to != from) {
                for part in [0., 0.1, 0.5, 0.99] {
                    let flight = Flight::new(rest(from, 50.), rest(*to, 400.), part);
                    let travels = flight.flyer.is_some() || flight.drive.is_some();
                    assert!(travels, "{from:?} to {to:?}");
                    assert!(flight.flyer.is_none() || flight.is_away);
                }
            }
        }
    }

    #[test]
    fn a_cover_leaves_from_one_place_and_lands_in_the_other() {
        let (from, to) = (rest(None, 50.), rest(Some(PageStyle::Split), 400.));
        let at = |part: f32| {
            Flight::new(from, to, part)
                .flyer
                .map(|it| (it.at, it.radius))
        };
        assert_eq!(at(0.), Some((from.place, from.radius)));
        assert_eq!(at(1.), Some((to.place, to.radius)));
    }
}
