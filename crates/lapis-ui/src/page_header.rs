//! The top of a page about one thing: its cover, what it is, its name, who
//! made it, and what one can do with it.

use gpui::{
    AnyElement, App, ClickEvent, ElementId, FontWeight, IntoElement, Pixels, RenderOnce,
    SharedString, TextRun, Window, canvas, div, prelude::*, px, relative,
};

use crate::{
    ActiveTheme, Avatar, ComponentMeta, ComponentUse, Cover, CoverArt, PageScroll, Skeleton,
    component_meta, metrics,
};

static META: ComponentMeta = component_meta!("PageHeader");

/// The side of the cover, for loading a picture of that size.
const COVER: f32 = 176.;
/// The same in a window with little width.
const SMALL_COVER: f32 = 140.;
/// A page area narrower than this counts as that.
const NARROW: f32 = 620.;
const INTRODUCTION: f32 = 640.;

/// The introduction: folded to one line, unfolded by the user.
struct Introduction {
    open: bool,
    /// Longer than the line it has.
    long: bool,
}

/// The header of a page. It scrolls away with the page; once its title has
/// gone under the top bar the shell shows the title there.
#[derive(IntoElement)]
pub struct PageHeader {
    id: ElementId,
    scroll: PageScroll,
    cover: CoverArt,
    kind: SharedString,
    title: SharedString,
    owner: Option<(SharedString, Option<gpui::ImageSource>)>,
    made: Option<SharedString>,
    introduction: Option<SharedString>,
    facts: Vec<SharedString>,
    actions: Vec<AnyElement>,
    usage: ComponentUse,
}

impl PageHeader {
    #[track_caller]
    pub fn new(
        id: impl Into<ElementId>,
        scroll: &PageScroll,
        title: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            scroll: scroll.clone(),
            cover: CoverArt::default(),
            kind: SharedString::default(),
            title: title.into(),
            owner: None,
            made: None,
            introduction: None,
            facts: Vec::new(),
            actions: Vec::new(),
            usage: ComponentUse::new(&META),
        }
    }

    /// The side of the cover in this window.
    pub fn cover_size(window: &Window) -> Pixels {
        if window.viewport_size().width - px(metrics::PAGE_LEFT) <= px(NARROW) {
            px(SMALL_COVER)
        } else {
            px(COVER)
        }
    }

    pub fn cover(mut self, art: impl Into<CoverArt>) -> Self {
        self.cover = art.into();
        self
    }

    /// What the page is about, in a word: `歌单`.
    pub fn kind(mut self, kind: impl Into<SharedString>) -> Self {
        self.kind = kind.into();
        self
    }

    pub fn owner(
        mut self,
        name: impl Into<SharedString>,
        avatar: Option<gpui::ImageSource>,
    ) -> Self {
        self.owner = Some((name.into(), avatar));
        self
    }

    /// Next to the owner: when it was made.
    pub fn made(mut self, made: impl Into<SharedString>) -> Self {
        self.made = Some(made.into());
        self
    }

    pub fn introduction(mut self, text: Option<impl Into<SharedString>>) -> Self {
        self.introduction = text.map(Into::into).filter(|text| !text.is_empty());
        self
    }

    /// A number worth knowing, already in words.
    pub fn fact(mut self, fact: impl Into<SharedString>) -> Self {
        self.facts.push(fact.into());
        self
    }

    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }

    /// The same header while nothing is known yet.
    pub fn loading(window: &Window) -> impl IntoElement + use<> {
        let size = Self::cover_size(window);
        let bar =
            |width: f32, height: f32| Skeleton::new().w(px(width)).h(px(height)).rounded_full();
        let button = || Skeleton::new().w(px(102.)).h(px(32.)).rounded(px(8.));
        frame()
            .child(Skeleton::new().flex_none().size(size).rounded(px(12.)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(bar(32., 9.))
                    .child(div().mt(px(18.)).child(bar(260., 20.)))
                    .child(div().mt(px(20.)).child(bar(120., 9.)))
                    .child(div().mt(px(15.)).child(bar(170., 9.)))
                    .child(
                        div()
                            .mt(px(22.))
                            .flex()
                            .gap(px(8.))
                            .child(button())
                            .child(button()),
                    ),
            )
    }
}

fn frame() -> gpui::Div {
    div()
        .relative()
        .flex()
        .items_end()
        .gap(px(24.))
        .px(px(metrics::GUTTER))
        .pt(px(18.))
        .pb(px(22.))
}

/// Roughly how wide a title is, in Latin letters.
fn letters(text: &str) -> usize {
    text.chars().map(|c| if c > '\u{ff}' { 2 } else { 1 }).sum()
}

impl RenderOnce for PageHeader {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let size = Self::cover_size(window);
        let state =
            window.use_keyed_state((self.id.clone(), "introduction"), cx, |_, _| Introduction {
                open: false,
                long: false,
            });
        let (open, long) = {
            let state = state.read(cx);
            (state.open, state.long)
        };
        let introduction = self.introduction.map(|text| {
            let theme = cx.theme();
            let measure = {
                let (state, text, font) = (state.clone(), text.clone(), theme.font());
                let size = theme.text_body;
                canvas(
                    move |bounds, window, cx| {
                        let run = TextRun {
                            len: text.len(),
                            font: font.clone(),
                            color: gpui::black(),
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        };
                        // Several paragraphs never fit one line.
                        let long = text.contains('\n') || {
                            let line =
                                window
                                    .text_system()
                                    .shape_line(text.clone(), size, &[run], None);
                            // Room the button takes from the line.
                            line.width() > bounds.size.width.min(px(INTRODUCTION))
                        };
                        if state.read(cx).long != long {
                            state.update(cx, |state, cx| {
                                state.long = long;
                                cx.notify();
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
                .size_full()
            };
            let line = text.split('\n').next().map(SharedString::new);
            let unfold = long.then(|| {
                let state = state.clone();
                div()
                    .id("unfold")
                    .flex_none()
                    .cursor_pointer()
                    .text_size(theme.text_small)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .hover(|style| style.underline())
                    .on_click(move |_: &ClickEvent, _, cx| {
                        state.update(cx, |state, cx| {
                            state.open = !state.open;
                            cx.notify();
                        });
                    })
                    .child(if open { "收起" } else { "展开" })
            });
            div()
                .relative()
                .text_color(theme.text_secondary)
                .child(measure)
                .child(
                    div()
                        .max_w(px(INTRODUCTION))
                        .flex()
                        .items_end()
                        .gap(px(4.))
                        .child(if open {
                            div()
                                .min_w_0()
                                .line_height(relative(1.6))
                                .child(text)
                                .into_any_element()
                        } else {
                            div().min_w_0().truncate().children(line).into_any_element()
                        })
                        .children(unfold),
                )
        });

        let theme = cx.theme();
        let small = |div: gpui::Div| {
            div.text_size(theme.text_small)
                .text_color(theme.text_tertiary)
        };
        // A long name takes two smaller lines before it is cut.
        let title = div().relative().child(self.scroll.title_marker());
        let title = if letters(&self.title) > 34 {
            title.child(
                div()
                    .text_size(px(21.))
                    .line_height(relative(1.3))
                    .line_clamp(2)
                    .child(self.title.clone()),
            )
        } else {
            title.child(
                div()
                    .text_size(theme.text_display)
                    .line_height(relative(1.3))
                    .truncate()
                    .child(self.title.clone()),
            )
        };
        let by = (self.owner.is_some() || self.made.is_some()).then(|| {
            small(div())
                .flex()
                .items_center()
                .gap(px(10.))
                .children(self.owner.map(|(name, image)| {
                    let avatar = Avatar::new(px(20.)).name(name.clone());
                    let avatar = match image {
                        Some(image) => avatar.image(image),
                        None => avatar,
                    };
                    div()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_color(theme.text_secondary)
                        .font_weight(FontWeight::MEDIUM)
                        .child(avatar)
                        .child(div().truncate().child(name))
                }))
                .children(self.made)
        });
        let facts = (!self.facts.is_empty()).then(|| {
            small(div()).child(
                self.facts
                    .iter()
                    .map(SharedString::as_ref)
                    .collect::<Vec<_>>()
                    .join("  ·  "),
            )
        });
        let meta = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(5.))
            .child(
                div()
                    .text_size(theme.text_small)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.accent)
                    .child(self.kind),
            )
            .child(title.font_weight(FontWeight::BOLD))
            .children(by)
            .children(introduction)
            .children(facts)
            .child(
                div()
                    .pt(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .children(self.actions),
            );
        let header = frame()
            .id(self.id)
            .when(open, |header| header.items_start())
            .child(
                div()
                    .flex_none()
                    .rounded(theme.radius_lg)
                    .shadow(theme.shadow_cover())
                    .child(Cover::new(self.cover, size).radius(theme.radius_lg)),
            )
            .child(meta);
        let title = self.title;
        self.usage.text(|| title).tag(header)
    }
}
