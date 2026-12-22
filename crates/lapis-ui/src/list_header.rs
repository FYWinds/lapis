//! The top of a page that is a list of the user's own: its title, what there is
//! of it, and what one can do with all of that.

use gpui::{
    AnyElement, App, ClickEvent, ElementId, FontWeight, IntoElement, Pixels, RenderOnce,
    SharedString, Window, div, prelude::*, px, relative,
};

use crate::{
    ActiveTheme, ComponentMeta, ComponentUse, PageRoom, PageScroll, component_meta, metrics, tipped,
};

static META: ComponentMeta = component_meta!("ListHeader");

/// A page narrower than this has no room for something beside the title.
const NARROW: f32 = 660.;

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

struct Other {
    title: SharedString,
    count: Option<(SharedString, SharedString)>,
    before: bool,
    open: ClickHandler,
}

#[derive(IntoElement)]
pub struct ListHeader {
    id: ElementId,
    scroll: PageScroll,
    title: SharedString,
    other: Option<Other>,
    facts: Vec<SharedString>,
    line: Option<AnyElement>,
    actions: Vec<AnyElement>,
    aside: Option<AnyElement>,
    is_steady: bool,
    usage: ComponentUse,
}

impl ListHeader {
    #[track_caller]
    pub fn new(
        id: impl Into<ElementId>,
        scroll: &PageScroll,
        title: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            scroll: scroll.clone(),
            title: title.into(),
            other: None,
            facts: Vec::new(),
            line: None,
            actions: Vec::new(),
            aside: None,
            is_steady: false,
            usage: ComponentUse::new(&META),
        }
    }

    /// Whether there is no room for something beside the title.
    pub fn is_narrow(window: &Window, cx: &App) -> bool {
        Self::width(window, cx) <= px(NARROW)
    }

    /// Of the page, with what is left and right of its content.
    pub fn width(window: &Window, cx: &App) -> Pixels {
        window.viewport_size().width - px(metrics::PAGE_LEFT) - PageRoom::get(cx).right
    }

    /// The title of the other half of the page, `before` this one or after it,
    /// and what a click on it does. `count` is a number at its corner and what
    /// that means.
    pub fn other(
        mut self,
        title: impl Into<SharedString>,
        before: bool,
        count: Option<(SharedString, SharedString)>,
        open: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.other = Some(Other {
            title: title.into(),
            count,
            before,
            open: Box::new(open),
        });
        self
    }

    /// A number worth knowing, already in words.
    pub fn fact(mut self, fact: impl Into<SharedString>) -> Self {
        self.facts.push(fact.into());
        self
    }

    /// Stands where the facts do, for as long as there is something to tell.
    pub fn line(mut self, line: impl IntoElement) -> Self {
        self.line = Some(line.into_any_element());
        self
    }

    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }

    /// At the right end, or below all else in a narrow page.
    pub fn aside(mut self, aside: impl IntoElement) -> Self {
        self.aside = Some(aside.into_any_element());
        self
    }

    /// Something so small that there is always room for it beside the title,
    /// on the same middle.
    pub fn beside(mut self, aside: impl IntoElement) -> Self {
        self.is_steady = true;
        self.aside(aside)
    }
}

impl RenderOnce for ListHeader {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let is_steady = self.is_steady;
        let narrow = Self::is_narrow(window, cx) && !is_steady;
        let theme = cx.theme();
        let big = || {
            div()
                .flex_none()
                .whitespace_nowrap()
                .text_size(theme.text_display)
                .line_height(relative(1.3))
                .font_weight(FontWeight::BOLD)
        };
        let title = big()
            .relative()
            .child(self.scroll.title_marker())
            .child(self.title.clone());
        let (mut titles, mut before) = (vec![title.into_any_element()], false);
        if let Some(other) = self.other {
            let ink = theme.text_secondary;
            let open = other.open;
            let count = other.count.map(|(count, tip)| {
                let mark = div()
                    .h(px(16.))
                    .min_w(px(16.))
                    .px(px(5.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(theme.ink(0.1))
                    .text_size(theme.text_caption)
                    .line_height(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_secondary)
                    .child(count);
                div()
                    .absolute()
                    .left(relative(1.))
                    .ml(px(4.))
                    .top(px(5.))
                    .child(tipped("other-count", tip, mark))
            });
            let element = big()
                .id("other")
                .relative()
                .cursor_pointer()
                .text_color(theme.text_tertiary.opacity(0.7))
                .hover(move |style| style.text_color(ink))
                .on_click(open)
                .child(other.title)
                .children(count);
            before = other.before;
            titles.push(element.into_any_element());
        }
        if before {
            titles.reverse();
        }
        let facts = (self.line.is_none() && !self.facts.is_empty())
            .then(|| SharedString::from(self.facts.join("  ·  ")));
        let line = (self.line.is_some() || facts.is_some()).then(|| {
            div()
                .h(px(17.))
                .flex()
                .items_center()
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .whitespace_nowrap()
                .children(self.line)
                .children(facts)
        });
        let actions = (!self.actions.is_empty()).then(|| {
            div()
                .pt(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .children(self.actions)
        });
        let words = div()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(5.))
            .when(!narrow, |words| words.flex_1())
            .child(div().flex().gap(px(20.)).children(titles))
            .children(line)
            .children(actions);
        let header = div()
            .id(self.id)
            .px(px(metrics::GUTTER))
            .pt(px(22.))
            .pb(px(16.))
            .flex()
            .map(|header| {
                if narrow {
                    header.flex_col().gap(px(16.))
                } else if is_steady {
                    header.items_center().gap(px(24.))
                } else {
                    header.items_end().gap(px(24.))
                }
            })
            .child(words)
            .children(self.aside);
        let title = self.title;
        self.usage.text(|| title).tag(header)
    }
}
