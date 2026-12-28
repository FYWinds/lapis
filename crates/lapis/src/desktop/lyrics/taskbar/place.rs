//! Finds the place for the lyrics on a horizontal taskbar, in physical pixels
//! from its left edge.

use lapis_store::settings::DesktopAlignment;

use crate::desktop::geometry::physical;

/// Distance to the things on either side.
const GAP: f32 = 12.;
/// The lyrics are hidden if there is less space than this.
const SHORTEST: f32 = 120.;
/// Keeps the lyrics from filling a wide taskbar.
const LONGEST: f32 = 480.;

/// A horizontal range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: i32,
    pub end: i32,
}

impl Span {
    pub fn length(self) -> i32 {
        self.end - self.start
    }

    pub fn overlaps(self, other: Self) -> bool {
        self.start < other.end && other.start < self.end
    }
}

/// Where to show the lyrics on a taskbar of this width: in the largest space
/// between the ranges in `taken`, or `None` if all of them are too small.
/// `now` is the place where they currently are.
pub fn place(
    width: i32,
    taken: &[Span],
    alignment: DesktopAlignment,
    now: Option<Span>,
    scale: f32,
) -> Option<Span> {
    let spaces: Vec<_> = spaces(width, taken, physical(GAP, scale))
        .into_iter()
        .filter(|space| space.length() >= physical(SHORTEST, scale))
        .collect();
    let largest = *spaces.iter().max_by_key(|space| space.length())?;
    // With centered buttons there are two spaces of a similar size. Do not jump
    // between them whenever a button appears.
    let space = now
        .and_then(|now| spaces.into_iter().find(|space| space.overlaps(now)))
        .filter(|space| space.length() * 5 >= largest.length() * 4)
        .unwrap_or(largest);
    let length = space.length().min(physical(LONGEST, scale));
    let start = match alignment {
        DesktopAlignment::Start => space.start,
        DesktopAlignment::Center => space.start + (space.length() - length) / 2,
        DesktopAlignment::End => space.end - length,
    };
    Some(Span {
        start,
        end: start + length,
    })
}

/// The ranges between those in `taken`, which may overlap, with a margin at both
/// ends.
fn spaces(width: i32, taken: &[Span], margin: i32) -> Vec<Span> {
    let mut taken = taken.to_vec();
    taken.sort_by_key(|span| span.start);
    let end = Span {
        start: width,
        end: width,
    };
    let mut free_from = 0;
    let mut spaces = Vec::new();
    for span in taken.into_iter().chain([end]) {
        spaces.push(Span {
            start: free_from + margin,
            end: span.start - margin,
        });
        free_from = free_from.max(span.end);
    }
    spaces
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn span(start: i32, end: i32) -> Span {
        Span { start, end }
    }

    /// A 4K screen at 150 %: the start button, four programs, a window of
    /// another program that slightly overlaps the notification area, and the
    /// notification area.
    const WIDTH: i32 = 3840;
    const TAKEN: [Span; 7] = [
        span(3213, 3840),
        span(0, 83),
        span(83, 149),
        span(149, 215),
        span(215, 281),
        span(281, 347),
        span(2920, 3215),
    ];

    #[test]
    fn it_is_in_the_largest_space_with_a_limited_length() {
        let at = |alignment| place(WIDTH, &TAKEN, alignment, None, 1.5);
        assert_eq!(at(DesktopAlignment::Start), Some(span(365, 1085)));
        assert_eq!(at(DesktopAlignment::Center), Some(span(1273, 1993)));
        assert_eq!(at(DesktopAlignment::End), Some(span(2182, 2902)));
    }

    #[test]
    fn it_gets_shorter_with_every_button_until_it_does_not_fit() {
        let with_buttons = |end| {
            let taken = [&TAKEN[..], &[span(347, end)]].concat();
            place(WIDTH, &taken, DesktopAlignment::End, None, 1.5)
        };
        assert_eq!(with_buttons(2164), Some(span(2182, 2902)));
        assert_eq!(with_buttons(2500), Some(span(2518, 2902)));
        assert_eq!(with_buttons(2704), Some(span(2722, 2902)));
        assert_eq!(with_buttons(2705), None);
        assert_eq!(with_buttons(WIDTH), None);
    }

    #[test]
    fn it_only_moves_to_another_space_that_is_clearly_larger() {
        let at = |buttons, now| place(1920, &[buttons], DesktopAlignment::End, now, 1.);
        let left = at(span(900, 1000), None);
        assert_eq!(left, Some(span(1428, 1908)));
        let right = left;
        let left = at(span(960, 1060), None);
        assert_eq!(left, Some(span(468, 948)));
        // The space on the right is slightly smaller now.
        assert_eq!(at(span(960, 1060), right), right);
        assert_eq!(at(span(1200, 1300), right), Some(span(708, 1188)));
    }
}
