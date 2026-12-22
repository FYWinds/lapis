//! How wide a piece of text is, for what has to decide before it is laid out
//! who gives way.

use gpui::{App, FontWeight, Pixels, SharedString, TextRun, Window, px};

/// On one line, in the font of the window. Lines are remembered from one frame
/// to the next, so asking again costs next to nothing.
pub fn text_width(
    text: impl Into<SharedString>,
    size: Pixels,
    weight: FontWeight,
    window: &Window,
    _cx: &App,
) -> Pixels {
    let text = text.into();
    if text.is_empty() {
        return px(0.);
    }
    let style = window.text_style();
    let mut font = style.font();
    font.weight = weight;
    let run = TextRun {
        len: text.len(),
        font,
        color: style.color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window.text_system().shape_line(text, size, &[run], None);
    line.width
}
