//! Display names of the lyrics options, for the control strip and the settings.

use lapis_store::settings::{DesktopAlignment, LyricDirection, LyricsStyle, SecondLine};

use crate::text::{common, desktop_lyrics as text};

pub fn styles() -> [(LyricsStyle, &'static str); 2] {
    [
        (LyricsStyle::Floating, text::floating()),
        (LyricsStyle::Taskbar, text::taskbar()),
    ]
}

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

/// Vertical text is aligned to the top or bottom instead of left or right.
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
