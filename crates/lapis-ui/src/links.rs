use std::rc::Rc;

use gpui::{
    App, ElementId, FontWeight, HighlightStyle, InteractiveText, IntoElement, Pixels, RenderOnce,
    SharedString, StyledText, UnderlineStyle, Window, div, prelude::*, px,
};

use lapis_text::Script;

use crate::measure::text_width;
use crate::{Scripted as _, Wording};

type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

/// A line of text with links in it, such as the artists of a song. It is
/// truncated if it is too long. Clicks on a link do not reach the elements
/// around the line.
#[derive(IntoElement, Clone)]
pub struct LinkText {
    id: ElementId,
    parts: Vec<(SharedString, Option<Handler>)>,
    script: Script,
}

impl LinkText {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            parts: Vec::new(),
            script: Script::default(),
        }
    }

    /// Sets the script of the whole line, which uses a single font.
    pub fn script(mut self, script: Script) -> Self {
        self.script = script;
        self
    }

    pub fn text(mut self, text: impl Into<SharedString>) -> Self {
        self.parts.push((text.into(), None));
        self
    }

    pub fn link(
        mut self,
        text: impl Into<SharedString>,
        open: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.parts.push((text.into(), Some(Rc::new(open))));
        self
    }

    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    /// Width of the text on one line, without truncation.
    pub fn width(&self, size: Pixels, window: &Window, cx: &App) -> Pixels {
        let text: String = self.parts.iter().map(|(text, _)| &**text).collect();
        let text = Wording::new(text, self.script);
        text_width(text, size, FontWeight::NORMAL, window, cx)
    }
}

impl RenderOnce for LinkText {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let line = div().min_w_0().truncate().script(self.script);
        let has_links = self.parts.iter().any(|(_, open)| open.is_some());
        let mut text = String::new();
        let (mut ranges, mut handlers) = (Vec::new(), Vec::new());
        for (part, open) in self.parts {
            let from = text.len();
            text.push_str(&part);
            if let Some(open) = open {
                ranges.push(from..text.len());
                handlers.push(open);
            }
        }
        if !has_links {
            return line.child(text);
        }
        let hovered = window.use_keyed_state((self.id.clone(), "hovered"), cx, |_, _| None);
        let lit = (*hovered.read(cx)).and_then(|index: usize| ranges.get(index).cloned());
        let underline = HighlightStyle {
            underline: Some(UnderlineStyle {
                thickness: px(1.),
                ..UnderlineStyle::default()
            }),
            ..HighlightStyle::default()
        };
        let styled = StyledText::new(text).with_highlights(lit.map(|range| (range, underline)));
        let places = ranges.clone();
        let interactive = InteractiveText::new(self.id, styled)
            .on_click(ranges, move |index, window, cx| {
                cx.stop_propagation();
                handlers[index](window, cx);
            })
            .on_hover(move |at, _, _, cx| {
                let now = at.and_then(|at| places.iter().position(|range| range.contains(&at)));
                if *hovered.read(cx) != now {
                    hovered.update(cx, |hovered, cx| {
                        *hovered = now;
                        cx.notify();
                    });
                }
            });
        line.child(interactive)
    }
}
