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

#[cfg(test)]
mod tests {
    use gpui::{
        Context, IntoElement, ParentElement as _, Render, StyledText, TestAppContext,
        TestDispatcher, TextLayout, div,
    };

    use super::*;

    const TITLES: [&str; 5] = [
        "Paper Letters",
        "Two Way Waltz",
        "Avalanche To Yours",
        "Type AV, Take WA",
        "晚风 (Live at Tower)",
    ];

    /// Titles in the middle of a page, each as wide as itself.
    struct Titles {
        lines: usize,
        drawn: Vec<TextLayout>,
    }

    impl Render for Titles {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let titles = TITLES.map(StyledText::new);
            self.drawn = titles.iter().map(|title| title.layout().clone()).collect();
            let lines = self.lines;
            let titles =
                titles.map(|title| div().child(at_most(lines, div().w_full()).child(title)));
            div()
                .w(px(800.))
                .flex()
                .flex_col()
                .items_center()
                .font_family("Segoe UI")
                .font_weight(FontWeight(650.))
                .text_size(px(24.))
                .children(titles)
        }
    }

    #[test]
    fn a_title_with_room_on_both_sides_is_not_cut() {
        // The letters of the text system for tests are all equally far apart.
        let mut cx = TestAppContext::build_with_text_system(
            TestDispatcher::new(0),
            None,
            gpui_platform::current_text_system(),
        );
        for lines in [1, 2] {
            let (view, cx) = cx.add_window_view(|_, _| Titles {
                lines,
                drawn: Vec::new(),
            });
            cx.run_until_parked();
            let drawn: Vec<_> = view.read_with(cx, |view, _| {
                view.drawn.iter().map(TextLayout::wrapped_text).collect()
            });
            assert_eq!(drawn, TITLES, "in {lines} lines");
        }
    }
}
