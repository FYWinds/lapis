//! How wide a piece of text is, for what has to decide before it is laid out
//! who gives way.

use gpui::{App, Font, FontWeight, Hsla, Pixels, SharedString, TextRun, Window, px};

/// On one line, in the font of the window. Lines are remembered from one frame
/// to the next, so asking again costs next to nothing.
pub fn text_width(
    text: impl Into<SharedString>,
    size: Pixels,
    weight: FontWeight,
    window: &Window,
    _cx: &App,
) -> Pixels {
    let mut font = window.text_style().font();
    font.weight = weight;
    line_width(text, font, size, window)
}

/// The same in any font.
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
