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

const GROUP: &str = "section";

type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

/// A part of a page with a heading. It is as wide as the page: the heading is
/// placed at the page margin, and the contents set their own margin.
#[derive(IntoElement)]
pub struct Section {
    id: ElementId,
    title: SharedString,
    before: Option<AnyElement>,
    note: Option<SharedString>,
    tools: Vec<AnyElement>,
    beside: Vec<AnyElement>,
    quiet: Vec<AnyElement>,
    is_reached: bool,
    act: Option<(IconName, SharedString, Handler)>,
    more: Option<(SharedString, Handler)>,
    left: f32,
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
            beside: Vec::new(),
            quiet: Vec::new(),
            is_reached: false,
            act: None,
            more: None,
            left: metrics::GUTTER,
            body: Vec::new(),
            usage: ComponentUse::new(&META),
        }
    }

    /// A small picture before the heading.
    pub fn before(mut self, before: impl IntoElement) -> Self {
        self.before = Some(before.into_any_element());
        self
    }

    /// A few words in a muted color after the heading.
    pub fn note(mut self, note: impl Into<SharedString>) -> Self {
        self.note = Some(note.into());
        self
    }

    /// Adds a control at the right end of the heading, before the `more` link.
    pub fn tool(mut self, tool: impl IntoElement) -> Self {
        self.tools.push(tool.into_any_element());
        self
    }

    /// Adds a control right after the heading, to choose what the section shows.
    pub fn beside_heading(mut self, tool: impl IntoElement) -> Self {
        self.beside.push(tool.into_any_element());
        self
    }

    /// Adds a small button that is only visible while the section is hovered.
    pub fn quiet_tool(mut self, tool: impl IntoElement) -> Self {
        self.quiet.push(tool.into_any_element());
        self
    }

    /// Keeps the quiet tools visible, for as long as one of them has a menu
    /// open.
    pub fn reached(mut self, is_reached: bool) -> Self {
        self.is_reached = is_reached;
        self
    }

    /// A muted button before the `more` link, for example for another batch.
    pub fn act(
        mut self,
        icon: IconName,
        label: impl Into<SharedString>,
        act: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.act = Some((icon, label.into(), Rc::new(act)));
        self
    }

    /// For a section right of another one, whose margin is enough for both.
    pub fn beside(mut self) -> Self {
        self.left = 0.;
        self
    }

    /// A link to the full contents. Clicking the heading opens them as well.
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

/// A muted text button for the heading row.
fn pill(
    id: ElementId,
    face: impl IntoElement,
    act: Handler,
    window: &mut Window,
    cx: &mut App,
) -> gpui::Stateful<gpui::Div> {
    let focus = focus_of(&id, window, cx).tab_stop(true);
    let ring = focus_ring(&focus, px(13.), window, cx);
    let theme = cx.theme();
    let (hover, text) = (theme.hover, theme.text);
    div()
        .id(id)
        .relative()
        .track_focus(&focus)
        .key_context(PRESSED)
        .flex_none()
        .h(px(26.))
        .pl(px(10.))
        .pr(px(6.))
        .flex()
        .items_center()
        .rounded(px(13.))
        .text_size(theme.text_small)
        .text_color(theme.text_secondary)
        .cursor_pointer()
        .hover(move |style| style.bg(hover).text_color(text))
        .on_click(move |_, window, cx| act(window, cx))
        .child(face)
        .children(ring)
}

impl RenderOnce for Section {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let act = self.act.map(|(icon, label, act)| {
            let icon = Icon::new(icon).size(px(13.));
            let face = div()
                .flex()
                .items_center()
                .gap(px(5.))
                .child(icon)
                .child(label);
            let id = ElementId::from((self.id.clone(), "act"));
            // Without an icon at the end, both sides need the same padding.
            pill(id, face, act, window, cx).pr(px(10.))
        });
        let more = self.more.as_ref().map(|(label, open)| {
            let face = div()
                .flex()
                .items_center()
                .gap(px(2.))
                .child(label.clone())
                .child(Icon::new(IconName::ChevronRight).size(px(14.)));
            let id = ElementId::from((self.id.clone(), "more"));
            pill(id, face, open.clone(), window, cx).mr(px(-6.))
        });
        let theme = cx.theme();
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
        let note = self.note.map(|note| {
            div()
                .flex_none()
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .child(note)
        });
        let is_reached = self.is_reached;
        let quiet = (!self.quiet.is_empty()).then(|| {
            div()
                .flex_none()
                .flex()
                .when(!is_reached, |quiet| {
                    quiet
                        .invisible()
                        .group_hover(GROUP, |style| style.visible())
                })
                .children(self.quiet)
        });
        let head = div()
            .w_full()
            .min_h(px(28.))
            .mb(px(12.))
            .pl(px(self.left))
            .pr(px(metrics::GUTTER))
            .flex()
            .items_center()
            .gap(px(10.))
            .children(self.before)
            .child(heading)
            .children(note)
            .children(self.beside)
            .child(div().flex_1())
            .children(self.tools)
            .children(quiet)
            .children(act)
            .children(more);
        let section = div()
            .id(self.id)
            .group(GROUP)
            .w_full()
            .pb(px(metrics::SECTION_GAP))
            .child(head)
            .children(self.body);
        let title = self.title;
        self.usage.text(|| title).tag(section)
    }
}
