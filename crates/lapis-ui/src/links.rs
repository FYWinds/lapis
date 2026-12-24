use std::rc::Rc;

use gpui::{
    App, ElementId, FontWeight, HighlightStyle, InteractiveText, IntoElement, MouseButton,
    MouseDownEvent, Pixels, RenderOnce, SharedString, StyledText, UnderlineStyle, Window, div,
    prelude::*, px,
};

use lapis_text::Script;

use crate::floating::{ItemBuilder, offer};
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
    /// Items for the context menu, each for the part with this index.
    offers: Vec<(usize, ItemBuilder)>,
    script: Script,
}

impl LinkText {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            parts: Vec::new(),
            offers: Vec::new(),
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

    /// Adds `item` to the context menu when the last added part is pressed. See
    /// [`offering`](crate::offering).
    pub fn offering(mut self, item: ItemBuilder) -> Self {
        if let Some(last) = self.parts.len().checked_sub(1) {
            self.offers.push((last, item));
        }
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
        let has_links = self.parts.iter().any(|(_, open)| open.is_some());
        let mut text = String::new();
        let (mut ranges, mut handlers) = (Vec::new(), Vec::new());
        let (mut offers, mut offered) = (self.offers.into_iter().peekable(), Vec::new());
        for (index, (part, open)) in self.parts.into_iter().enumerate() {
            let from = text.len();
            text.push_str(&part);
            while let Some((_, item)) = offers.next_if(|(of, _)| *of == index) {
                offered.push((from..text.len(), item));
            }
            if let Some(open) = open {
                ranges.push(from..text.len());
                handlers.push(open);
            }
        }
        let line = |styled: &StyledText| {
            let layout = styled.layout().clone();
            div()
                .min_w_0()
                .truncate()
                .script(self.script)
                .when(!offered.is_empty(), |line| {
                    line.on_mouse_down(
                        MouseButton::Right,
                        move |event: &MouseDownEvent, window, cx| {
                            let Ok(at) = layout.index_for_position(event.position) else {
                                return;
                            };
                            let item = offered.iter().find(|(range, _)| range.contains(&at));
                            if let Some((_, item)) = item {
                                offer(item.clone(), event.position, window, cx);
                            }
                        },
                    )
                })
        };
        if !has_links {
            let styled = StyledText::new(text);
            return line(&styled).child(styled);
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
        let line = line(&styled);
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
