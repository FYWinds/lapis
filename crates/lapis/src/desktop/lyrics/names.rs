//! What the choices are called, on the strip beside the lyrics and in the
//! settings.

use lapis_store::settings::{DesktopAlignment, LyricDirection, SecondLine};

use crate::text::{common, desktop_lyrics as text};

pub fn second_lines() -> [(SecondLine, &'static str); 4] {
    [
        (SecondLine::None, text::second_none()),
        (SecondLine::Next, text::second_next()),
        (SecondLine::Translation, text::second_translation()),
        (SecondLine::Romanization, text::second_romanization()),
    ]
}

pub fn directions() -> [(LyricDirection, &'static str); 2] {
    [
        (LyricDirection::Horizontal, text::horizontal()),
        (LyricDirection::Vertical, text::vertical()),
    ]
}

/// The ends of a line are elsewhere when it goes down.
pub fn alignments(direction: LyricDirection) -> [(DesktopAlignment, &'static str); 3] {
    let (start, end) = match direction {
        LyricDirection::Horizontal => (common::align_left(), common::align_right()),
        LyricDirection::Vertical => (text::align_top(), text::align_bottom()),
    };
    [
        (DesktopAlignment::Start, start),
        (DesktopAlignment::Center, common::align_center()),
        (DesktopAlignment::End, end),
    ]
}
