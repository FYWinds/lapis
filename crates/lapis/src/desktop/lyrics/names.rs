//! What the choices are called, on the strip beside the lyrics and in the
//! settings.

use lapis_store::settings::{DesktopAlignment, LyricDirection, SecondLine};

pub const SECOND_LINES: [(SecondLine, &str); 4] = [
    (SecondLine::None, "不显示"),
    (SecondLine::Next, "下一句"),
    (SecondLine::Translation, "翻译"),
    (SecondLine::Romanization, "音译"),
];

pub const DIRECTIONS: [(LyricDirection, &str); 2] = [
    (LyricDirection::Horizontal, "横排"),
    (LyricDirection::Vertical, "竖排"),
];

/// The ends of a line are elsewhere when it goes down.
pub fn alignments(direction: LyricDirection) -> [(DesktopAlignment, &'static str); 3] {
    let (start, end) = match direction {
        LyricDirection::Horizontal => ("居左", "居右"),
        LyricDirection::Vertical => ("靠上", "靠下"),
    };
    [
        (DesktopAlignment::Start, start),
        (DesktopAlignment::Center, "居中"),
        (DesktopAlignment::End, end),
    ]
}
