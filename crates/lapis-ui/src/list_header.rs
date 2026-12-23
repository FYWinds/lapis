//! The header of a page that shows one of the user's own lists: the title, a few
//! figures, and actions for the whole list.

use gpui::{
    AnyElement, App, ClickEvent, ElementId, FontWeight, IntoElement, RenderOnce, SharedString,
    Window, div, prelude::*, px, relative,
};

use crate::press::Manner;
use crate::{
    ActiveTheme, ComponentMeta, ComponentUse, PageScroll, Theme, component_meta, metrics,
    page_width, tipped,
};

static META: ComponentMeta = component_meta!("ListHeader");

/// Pages up to this width have no space for an element next to the title.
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

    /// Whether the page is too narrow for an element next to the title.
    pub fn is_narrow(window: &Window, cx: &App) -> bool {
        page_width(window, cx) <= px(NARROW)
    }

    /// Adds the title of the other half of the page, placed `before` this one or
    /// after it. Clicking it calls `open`. `count` is a number at its corner and
    /// the tooltip for it.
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

    /// Adds a figure, already formatted as text.
    pub fn fact(mut self, fact: impl Into<SharedString>) -> Self {
        self.facts.push(fact.into());
        self
    }

    /// A line shown instead of the facts, such as a status message.
    pub fn line(mut self, line: impl IntoElement) -> Self {
        self.line = Some(line.into_any_element());
        self
    }

    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }

    /// An element at the right end, or below everything else on a narrow page.
    pub fn aside(mut self, aside: impl IntoElement) -> Self {
        self.aside = Some(aside.into_any_element());
        self
    }

    /// Like [`Self::aside`], for an element small enough to always fit next to
    /// the title. It is vertically centered.
    pub fn beside(mut self, aside: impl IntoElement) -> Self {
        self.is_steady = true;
        self.aside(aside)
    }
}

fn big(theme: &Theme) -> gpui::Div {
    div()
        .flex_none()
        .whitespace_nowrap()
        .text_size(theme.text_display)
        .line_height(relative(1.3))
        .font_weight(FontWeight::BOLD)
}

/// The title of the other half of the page, which opens it.
fn half(other: Other, window: &mut Window, cx: &mut App) -> AnyElement {
    let theme = cx.theme();
    let ink = theme.text_secondary;
    let (open, radius) = (other.open, theme.radius_sm);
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
    let id = ElementId::from("other");
    let element = gpui_base::Button::new(id.clone())
        .cursor_pointer()
        .text_color(theme.text_tertiary.opacity(0.7))
        .hover(move |style| style.text_color(ink))
        .child(big(theme).child(other.title))
        .children(count);
    let element = Manner::of(open).apply(&id, element, None, radius, window, cx);
    element.into_any_element()
}

impl RenderOnce for ListHeader {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let is_steady = self.is_steady;
        let narrow = Self::is_narrow(window, cx) && !is_steady;
        let other = self.other.map(|it| (it.before, half(it, window, cx)));
        let theme = cx.theme();
        let title = big(theme)
            .relative()
            .child(self.scroll.title_marker())
            .child(self.title.clone());
        let (mut titles, mut before) = (vec![title.into_any_element()], false);
        if let Some((is_before, element)) = other {
            before = is_before;
            titles.push(element);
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
