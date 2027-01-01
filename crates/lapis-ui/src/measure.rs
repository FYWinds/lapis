//! Measures text widths, for layout decisions that have to be made before the
//! text is laid out.

use gpui::{App, Font, FontWeight, Hsla, Pixels, SharedString, Styled, TextRun, Window, px};
use lapis_text::Script;

use crate::{Theme, Wording};

/// Redraws the current view in the next frame, for something measured during
/// layout that differs from what the view was drawn with. gpui drops redraws
/// requested while drawing. Do not refresh the whole window instead: positions
/// change in every frame of an animation.
pub(crate) fn redraw_view(window: &Window) {
    let view = window.current_view();
    window.on_next_frame(move |_, cx| cx.notify(view));
}

/// Width of `text` on a single line in the window's font. Shaped lines are
/// cached between frames, so repeated calls are cheap.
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

/// Like [`text_width`] for any font, which must
/// [match the script](Theme::font_for) of the text.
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

/// Truncates text with an ellipsis after `lines` lines.
///
/// A single line does not use a line clamp: gpui sums the letter widths for it,
/// which exceeds the real line width where letters are kerned, and would cut
/// off text in an element exactly as wide as the text.
pub fn at_most<E: Styled>(lines: usize, element: E) -> E {
    if lines == 1 {
        element.truncate()
    } else {
        element.line_clamp(lines).text_ellipsis()
    }
}
