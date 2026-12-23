//! How wide a piece of text is, for what has to decide before it is laid out
//! who gives way.

use gpui::{App, Font, FontWeight, Hsla, Pixels, SharedString, Styled, TextRun, Window, px};
use lapis_text::Script;

use crate::{Theme, Wording};

/// On one line, in the font of the window. Lines are remembered from one frame
/// to the next, so asking again costs next to nothing.
pub fn text_width(
    text: impl Into<Wording>,
    size: Pixels,
    weight: FontWeight,
    window: &Window,
    _cx: &App,
) -> Pixels {
    let text = text.into();
    let mut font = window.text_style().font();
    font.weight = weight;
    if text.script() != Script::Usual {
        font.fallbacks = Some(Theme::fallbacks(text.script()));
    }
    line_width(text.text().clone(), font, size, window)
}

/// The same in any font, which has to be [one for its script](Theme::font_for).
pub fn line_width(
    text: impl Into<SharedString>,
    font: Font,
    size: Pixels,
    window: &Window,
) -> Pixels {
    let text = text.into();
    if text.is_empty() {
        return px(0.);
    }
    let run = TextRun {
        len: text.len(),
        font,
        color: Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window.text_system().shape_line(text, size, &[run], None);
    line.width
}

/// Has text end in an ellipsis after so many lines.
///
/// A single line is not a clamp to one: gpui adds up the letters for that, which
/// is more than the line is wide where they stand closer together, and would cut
/// text in an element that is just as wide as the text.
pub fn at_most<E: Styled>(lines: usize, element: E) -> E {
    if lines == 1 {
        element.truncate()
    } else {
        element.line_clamp(lines).text_ellipsis()
    }
}
