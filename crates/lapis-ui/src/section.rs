use std::rc::Rc;

use gpui::{
    AnyElement, App, ElementId, FontWeight, IntoElement, RenderOnce, SharedString, Window, div,
    prelude::*, px,
};

use crate::focus::{PRESSED, focus_of};
use crate::{
    ActiveTheme, ComponentMeta, ComponentUse, Icon, IconName, component_meta, focus_ring, metrics,
};

static META: ComponentMeta = component_meta!("Section");

type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

/// Under a heading, one of several parts of a page. It is as wide as the page;
/// the heading stands at the margin, and what is under it keeps its own.
#[derive(IntoElement)]
pub struct Section {
    id: ElementId,
    title: SharedString,
    before: Option<AnyElement>,
    note: Option<SharedString>,
    tools: Vec<AnyElement>,
    more: Option<(SharedString, Handler)>,
    body: Vec<AnyElement>,
    usage: ComponentUse,
}

impl Section {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            before: None,
            note: None,
            tools: Vec::new(),
            more: None,
            body: Vec::new(),
            usage: ComponentUse::new(&META),
        }
    }

    /// A small picture before the heading.
    pub fn before(mut self, before: impl IntoElement) -> Self {
        self.before = Some(before.into_any_element());
        self
    }

    /// A few quiet words after the heading.
    pub fn note(mut self, note: impl Into<SharedString>) -> Self {
        self.note = Some(note.into());
        self
    }

    /// At the right end of the heading, before the way on.
    pub fn tool(mut self, tool: impl IntoElement) -> Self {
        self.tools.push(tool.into_any_element());
        self
    }

    /// Where there is more of it. The heading leads there, too.
    pub fn more(
        mut self,
        label: impl Into<SharedString>,
        open: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.more = Some((label.into(), Rc::new(open)));
        self
    }
}

impl ParentElement for Section {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.body.extend(elements);
    }
}

impl RenderOnce for Section {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let more_id = ElementId::from((self.id.clone(), "more"));
        let focus = focus_of(&more_id, window, cx);
        let ring = focus_ring(&focus, px(13.), window, cx);
        let theme = cx.theme();
        let (hover, text) = (theme.hover, theme.text);
        let open = self.more.as_ref().map(|(_, open)| open.clone());
        let heading = div()
            .id("heading")
            .min_w_0()
            .truncate()
            .text_size(theme.text_section)
            .font_weight(FontWeight::SEMIBOLD)
            .line_height(px(28.))
            .when_some(open, |heading, open| {
                heading
                    .cursor_pointer()
                    .on_click(move |_, window, cx| open(window, cx))
            })
            .child(self.title.clone());
        let more = self.more.map(|(label, open)| {
            div()
                .id(more_id)
                .relative()
                .track_focus(&focus)
                .key_context(PRESSED)
                .flex_none()
                .h(px(26.))
                .pl(px(10.))
                .pr(px(6.))
                .mr(px(-6.))
                .flex()
                .items_center()
                .gap(px(2.))
                .rounded(px(13.))
                .text_size(theme.text_small)
                .text_color(theme.text_secondary)
                .cursor_pointer()
                .hover(move |style| style.bg(hover).text_color(text))
                .on_click(move |_, window, cx| open(window, cx))
                .child(label)
                .child(Icon::new(IconName::ChevronRight).size(px(14.)))
                .children(ring)
        });
        let note = self.note.map(|note| {
            div()
                .flex_none()
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .child(note)
        });
        let head = div()
            .w_full()
            .min_h(px(28.))
            .mb(px(12.))
            .px(px(metrics::GUTTER))
            .flex()
            .items_center()
            .gap(px(10.))
            .children(self.before)
            .child(heading)
            .children(note)
            .child(div().flex_1())
            .children(self.tools)
            .children(more);
        let section = div()
            .id(self.id)
            .w_full()
            .pb(px(metrics::SECTION_GAP))
            .child(head)
            .children(self.body);
        let title = self.title;
        self.usage.text(|| title).tag(section)
    }
}
