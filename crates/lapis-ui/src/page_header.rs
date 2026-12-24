//! The header of a detail page: cover, kind, title, creators and actions.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, ElementId, FontWeight, IntoElement, Pixels, RenderOnce,
    SharedString, TextRun, Window, canvas, div, prelude::*, px, relative,
};
use gpui_base::{Transition, transition};

use crate::press::Manner;
use crate::text::parts as text;
use crate::{
    ActiveTheme, Avatar, Badge, ComponentMeta, ComponentUse, Cover, CoverArt, Icon, IconName,
    ItemBuilder, LinkText, PageScroll, Skeleton, Wording, component_meta, metrics, motion,
    offering, page_width,
};

static META: ComponentMeta = component_meta!("PageHeader");

/// Side length of the cover, for loading a picture of that size.
const COVER: f32 = 176.;
/// The same in a narrow page area.
const SMALL_COVER: f32 = 140.;
/// Page areas narrower than this use the narrow layout.
const NARROW: f32 = 620.;
const INTRODUCTION: f32 = 640.;
/// Line height beside the cover, and of an unfolded introduction.
const LINE: f32 = 1.4;
const OPEN_LINE: f32 = 1.6;

/// Size of a person's picture, and of the same in a narrow page area.
const PORTRAIT: f32 = 116.;
const SMALL_PORTRAIT: f32 = 96.;
/// Page areas narrower than this have no room for the aside next to a header.
const NO_ASIDE: f32 = 700.;

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// The introduction: folded to one line until the user unfolds it.
struct Introduction {
    open: bool,
    /// Whether the text does not fit on one line.
    long: bool,
    /// Height of the whole text, as last laid out.
    height: Rc<Cell<Pixels>>,
}

struct Owner {
    name: Wording,
    /// Whether a letter replaces a missing picture.
    has_letter: bool,
    avatar: Option<gpui::ImageSource>,
    open: ClickHandler,
    offers: Option<ItemBuilder>,
}

/// The header of a page. It scrolls with the page; once its title has scrolled
/// under the top bar, the shell shows the title there.
#[derive(IntoElement)]
pub struct PageHeader {
    id: ElementId,
    scroll: PageScroll,
    cover: CoverArt,
    kind: LinkText,
    title: Wording,
    title_offers: Option<ItemBuilder>,
    owner: Option<Owner>,
    /// The other creators, shown after the owner.
    others: Option<LinkText>,
    made: Option<SharedString>,
    introduction: Option<SharedString>,
    facts: Vec<SharedString>,
    badges: Vec<Badge>,
    actions: Vec<AnyElement>,
    bare: bool,
    back: Option<(SharedString, ClickHandler)>,
    portrait: Option<AnyElement>,
    marks: Vec<AnyElement>,
    aside: Option<AnyElement>,
    usage: ComponentUse,
}

fn is_narrow(window: &Window, cx: &App) -> bool {
    let page = page_width(window, cx);
    page <= px(NARROW)
}

impl PageHeader {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, scroll: &PageScroll, title: impl Into<Wording>) -> Self {
        Self {
            id: id.into(),
            scroll: scroll.clone(),
            cover: CoverArt::default(),
            kind: LinkText::new("kind"),
            title: title.into(),
            title_offers: None,
            owner: None,
            others: None,
            made: None,
            introduction: None,
            facts: Vec::new(),
            badges: Vec::new(),
            actions: Vec::new(),
            bare: false,
            back: None,
            portrait: None,
            marks: Vec::new(),
            aside: None,
            usage: ComponentUse::new(&META),
        }
    }

    /// The side of the cover in this window.
    pub fn cover_size(window: &Window, cx: &App) -> Pixels {
        px(if is_narrow(window, cx) {
            SMALL_COVER
        } else {
            COVER
        })
    }

    /// For a page that is part of another one, with a link back to it. The
    /// cover has [this size](Self::small_cover_size).
    pub fn small(
        mut self,
        back: impl Into<SharedString>,
        open: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.back = Some((back.into(), Box::new(open)));
        self
    }

    pub fn small_cover_size(window: &Window, cx: &App) -> Pixels {
        px(if is_narrow(window, cx) { 96. } else { 112. })
    }

    /// For a person: shows their picture, in [this size](Self::portrait_size),
    /// instead of a cover.
    pub fn portrait(mut self, picture: impl IntoElement) -> Self {
        self.portrait = Some(picture.into_any_element());
        self
    }

    pub fn portrait_size(window: &Window, cx: &App) -> f32 {
        if is_narrow(window, cx) {
            SMALL_PORTRAIT
        } else {
            PORTRAIT
        }
    }

    /// Adds a mark after the title. If the title is so long that it is set on
    /// two lines, the marks are shown before the facts instead.
    pub fn mark(mut self, mark: impl IntoElement) -> Self {
        self.marks.push(mark.into_any_element());
        self
    }

    /// Shown at the right end, or below everything else if there is no room.
    pub fn aside(mut self, aside: impl IntoElement) -> Self {
        self.aside = Some(aside.into_any_element());
        self
    }

    /// Shows no cover.
    pub fn bare(mut self) -> Self {
        self.bare = true;
        self
    }

    pub fn cover(mut self, art: impl Into<CoverArt>) -> Self {
        self.cover = art.into();
        self
    }

    /// What kind of item the page shows, in one word: `歌单`.
    pub fn kind(mut self, kind: impl Into<SharedString>) -> Self {
        self.kind = LinkText::new("kind").text(kind);
        self
    }

    /// Adds a link to the item this one belongs to, after the kind.
    pub fn part_of(
        mut self,
        what: impl Into<SharedString>,
        open: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        if !self.kind.is_empty() {
            self.kind = self.kind.text(" · ");
        }
        self.kind = self.kind.link(what, open);
        self
    }

    /// The creator. `open` runs when the name is clicked.
    pub fn owner(
        mut self,
        name: impl Into<Wording>,
        avatar: Option<gpui::ImageSource>,
        open: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.owner = Some(Owner {
            name: name.into(),
            has_letter: true,
            avatar,
            open: Box::new(open),
            offers: None,
        });
        self
    }

    /// Offers `item` in a context menu on the title.
    pub fn title_offering(mut self, item: ItemBuilder) -> Self {
        self.title_offers = Some(item);
        self
    }

    /// Offers `item` in a context menu on the owner's name.
    pub fn owner_offering(mut self, item: ItemBuilder) -> Self {
        if let Some(owner) = &mut self.owner {
            owner.offers = Some(item);
        }
        self
    }

    /// Shows no letter in place of a missing picture of the owner.
    pub fn without_letter(mut self) -> Self {
        if let Some(owner) = &mut self.owner {
            owner.has_letter = false;
        }
        self
    }

    /// The other creators, each with a link of their own. Shown after the owner.
    pub fn others(mut self, others: LinkText) -> Self {
        self.others = (!others.is_empty()).then_some(others);
        self
    }

    /// When it was created or updated, shown next to the owner.
    pub fn made(mut self, made: impl Into<SharedString>) -> Self {
        self.made = Some(made.into());
        self
    }

    pub fn introduction(mut self, text: Option<impl Into<SharedString>>) -> Self {
        self.introduction = text.map(Into::into).filter(|text| !text.is_empty());
        self
    }

    /// Adds a number, already formatted as text.
    pub fn fact(mut self, fact: impl Into<SharedString>) -> Self {
        self.facts.push(fact.into());
        self
    }

    /// Adds a badge below the facts, for example for the price.
    pub fn badge(mut self, badge: Badge) -> Self {
        self.badges.push(badge);
        self
    }

    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }

    /// Placeholder for the header while its data is loading, with a bar for
    /// each line.
    pub fn loading(window: &Window, cx: &App) -> impl IntoElement + use<> {
        let size = Self::cover_size(window, cx);
        let line = |height: f32, bar: Skeleton| {
            div()
                .h(px(height))
                .flex()
                .items_center()
                .child(bar.h(px((height * 0.52).min(20.))).rounded_full())
        };
        let bar = |width: f32| Skeleton::new().w(px(width));
        let button = || Skeleton::new().w(px(102.)).h(px(32.)).rounded(px(8.));
        frame(window, cx)
            .child(Skeleton::new().flex_none().size(size).rounded(px(12.)))
            .child(
                column()
                    .child(line(17., bar(32.)))
                    .child(line(36.5, bar(260.)))
                    .child(line(20., bar(120.)))
                    .child(line(18., Skeleton::new().w(relative(0.56))).max_w(px(INTRODUCTION)))
                    .child(line(17., bar(170.)))
                    .child(actions(window, cx).child(button()).child(button())),
            )
    }
}

impl PageHeader {
    /// Placeholder for the header of a person while its data is loading.
    pub fn loading_portrait(
        aside: AnyElement,
        window: &Window,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let line = |height: f32, bar: Skeleton| {
            div()
                .h(px(height))
                .flex()
                .items_center()
                .child(bar.h(px((height * 0.52).min(20.))).rounded_full())
        };
        let size = px(Self::portrait_size(window, cx));
        let button = Skeleton::new().w(px(102.)).h(px(32.)).rounded(px(8.));
        let head = frame(window, cx)
            .items_center()
            .child(Skeleton::new().flex_none().size(size).rounded_full())
            .child(
                column()
                    .child(line(31., Skeleton::new().w(px(180.))))
                    .child(line(18., Skeleton::new().w(px(220.))))
                    .child(line(17., Skeleton::new().w(px(90.))))
                    .child(actions(window, cx).child(button)),
            );
        beside(head, Some(aside), window, cx)
    }
}

/// Places `aside` at the right end of a header, or below it if there is no
/// room.
fn beside(header: gpui::Div, aside: Option<AnyElement>, window: &Window, cx: &App) -> gpui::Div {
    let page = page_width(window, cx);
    match aside {
        Some(aside) if page < px(NO_ASIDE) => div().child(header.pb(px(10.))).child(
            div()
                .px(px(metrics::GUTTER))
                .pb(px(22.))
                .flex()
                .child(aside),
        ),
        Some(aside) => header.child(div().flex_none().child(aside)),
        None => header,
    }
}

fn frame(window: &Window, cx: &App) -> gpui::Div {
    div()
        .relative()
        .flex()
        .items_end()
        .gap(px(if is_narrow(window, cx) { 18. } else { 24. }))
        .px(px(metrics::GUTTER))
        .pt(px(18.))
        .pb(px(22.))
}

/// The text and buttons beside the cover.
fn column() -> gpui::Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(5.))
        .line_height(relative(LINE))
}

fn actions(window: &Window, cx: &App) -> gpui::Div {
    let row = div().pt(px(8.)).flex().items_center();
    if is_narrow(window, cx) {
        row.gap(px(4.))
    } else {
        row.flex_wrap().gap(px(8.))
    }
}

/// The link back to the page this one is part of.
fn back(
    (title, open): (SharedString, ClickHandler),
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let theme = cx.theme();
    let (hover, text, radius) = (theme.hover, theme.text, px(12.));
    let id = ElementId::from("back");
    let button = gpui_base::Button::new(id.clone())
        .h(px(24.))
        .ml(px(-6.))
        .pl(px(4.))
        .pr(px(8.))
        .gap(px(2.))
        .rounded(radius)
        .text_size(theme.text_small)
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.text_secondary)
        .cursor_pointer()
        .hover(move |style| style.bg(hover).text_color(text))
        .child(Icon::new(IconName::ChevronLeft).size(px(13.)))
        .child(title);
    let button = Manner::of(open).apply(&id, button, None, radius, window, cx);
    div().flex().child(button).into_any_element()
}

/// The owner: picture and name in a button.
fn by(owner: Owner, window: &mut Window, cx: &mut App) -> AnyElement {
    let theme = cx.theme();
    let (text, radius) = (theme.text, px(10.));
    let avatar = Avatar::new(px(20.)).name(owner.name.text().clone());
    let avatar = match owner.avatar {
        Some(image) => Some(avatar.image(image)),
        None => owner.has_letter.then_some(avatar),
    };
    let id = ElementId::from("owner");
    let button = gpui_base::Button::new(id.clone())
        .min_w_0()
        .gap(px(6.))
        .line_height(relative(LINE))
        .text_color(theme.text_secondary)
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(move |style| style.text_color(text))
        .children(avatar)
        .child({
            let name = div().min_w_0().truncate().child(owner.name);
            match owner.offers {
                Some(item) => offering(name, item),
                None => name,
            }
        });
    Manner::of(owner.open)
        .apply(&id, button, None, radius, window, cx)
        .into_any_element()
}

/// Approximate width of a title, counted in Latin letters.
fn letters(text: &str) -> usize {
    text.chars().map(|c| if c > '\u{ff}' { 2 } else { 1 }).sum()
}

/// Returns whether the introduction is unfolded, and its element: one line with
/// a button to unfold it, or the whole text.
fn introduction(
    id: &ElementId,
    text: SharedString,
    window: &mut Window,
    cx: &mut App,
) -> (bool, AnyElement) {
    let state = window.use_keyed_state((id.clone(), "introduction"), cx, |_, _| Introduction {
        open: false,
        long: false,
        height: Rc::default(),
    });
    let (open, long, height) = {
        let state = state.read(cx);
        (state.open, state.long, state.height.clone())
    };
    let part = transition(
        (id.clone(), "unfolding"),
        if open { 1. } else { 0. },
        Transition::new(std::time::Duration::from_millis(300)).easing(motion::EMPHASIZED_OUT),
        window,
        cx,
    );
    let theme = cx.theme();
    let folded = theme.text_body * LINE;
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
                // Text with several paragraphs never fits on one line.
                let long = text.contains('\n') || {
                    let line = window
                        .text_system()
                        .shape_line(text.clone(), size, &[run], None);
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
    let (small, radius) = (theme.text_small, theme.radius_xs);
    let (ink, secondary) = (theme.text, theme.text_secondary);
    let unfold = long.then(|| {
        let id = ElementId::from("unfold");
        let button = gpui_base::Button::new(id.clone())
            .flex_none()
            .cursor_pointer()
            .line_height(relative(LINE))
            .text_size(small)
            .font_weight(FontWeight::MEDIUM)
            .text_color(ink)
            .hover(|style| style.underline())
            .child(if open { text::fold() } else { text::unfold() });
        Manner::of(move |_, _, cx| {
            state.update(cx, |state, cx| {
                state.open = !state.open;
                cx.notify();
            });
        })
        .apply(&id, button, None, radius, window, cx)
    });
    let words = if part > 0. {
        let whole = height.get().max(folded);
        div()
            .flex_1()
            .min_w_0()
            .h(folded + (whole - folded) * part)
            .overflow_hidden()
            .child(
                div()
                    .relative()
                    .line_height(relative(OPEN_LINE))
                    .child(
                        canvas(
                            move |bounds, window, _| {
                                if height.replace(bounds.size.height) != bounds.size.height {
                                    window.request_animation_frame();
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0()
                        .size_full(),
                    )
                    .child(text),
            )
    } else {
        let line = text.split('\n').next().map(SharedString::new);
        div().min_w_0().truncate().children(line)
    };
    let whole = div().relative().text_color(secondary).child(measure).child(
        div()
            .max_w(px(INTRODUCTION))
            .flex()
            .items_end()
            .gap(px(4.))
            .child(words)
            .children(unfold),
    );
    (open, whole.into_any_element())
}

impl RenderOnce for PageHeader {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let is_small = self.back.is_some();
        let size = if is_small {
            Self::small_cover_size(window, cx)
        } else {
            Self::cover_size(window, cx)
        };
        let (open, introduction) = self
            .introduction
            .map(|text| introduction(&self.id, text, window, cx))
            .unzip();
        let open = open.unwrap_or(false);
        let frame = frame(window, cx);
        let back = self.back.map(|it| back(it, window, cx));
        let owner = self.owner.map(|owner| by(owner, window, cx));

        let theme = cx.theme();
        let small = |div: gpui::Div| {
            div.text_size(theme.text_small)
                .text_color(theme.text_tertiary)
        };
        // A long title gets two lines of smaller text before it is truncated.
        let title = div()
            .relative()
            .line_height(relative(1.3))
            .font_weight(FontWeight::BOLD)
            .child(self.scroll.title_marker());
        let title = match self.title_offers {
            Some(item) => offering(title, item),
            None => title,
        };
        let is_long = letters(self.title.text()) > 34;
        let mut marks = (!self.marks.is_empty()).then(|| {
            div()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(6.))
                .children(self.marks)
        });
        let title = if is_long {
            title.child(
                div()
                    .text_size(theme.text_of(21.))
                    .line_clamp(2)
                    .text_ellipsis()
                    .child(self.title.clone()),
            )
        } else {
            title.child(
                div()
                    .text_size(if is_small || self.portrait.is_some() {
                        px(24.)
                    } else {
                        theme.text_display
                    })
                    .truncate()
                    .child(self.title.clone()),
            )
        };
        let title = match marks.take_if(|_| !is_long) {
            // Long marks shrink before the title does.
            Some(mut marks) => {
                marks.style().flex_shrink = Some(1000.);
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(title.min_w_0())
                    .child(marks)
            }
            None => title,
        };
        let by = (owner.is_some() || self.made.is_some()).then(|| {
            small(div())
                .flex()
                .items_center()
                .gap(px(10.))
                .children(owner)
                .children(self.others.map(|others| {
                    div()
                        .min_w_0()
                        .flex()
                        .gap(px(10.))
                        .child(div().opacity(0.6).child("/"))
                        .child(
                            div()
                                .min_w_0()
                                .text_color(theme.text_secondary)
                                .font_weight(FontWeight::MEDIUM)
                                .child(others),
                        )
                }))
                .children(self.made.map(|made| div().flex_none().child(made)))
        });
        let facts = (!self.facts.is_empty()).then(|| {
            let facts = self.facts.iter().map(SharedString::as_ref);
            let facts = facts.collect::<Vec<_>>().join("  ·  ");
            small(div())
                .flex()
                .items_center()
                .gap(px(10.))
                .children(marks)
                .child(div().flex_none().child(facts))
        });
        let badges = (!self.badges.is_empty())
            .then(|| div().flex().flex_wrap().gap(px(6.)).children(self.badges));
        // The page of a person does not need to state its kind.
        let kind = self.portrait.is_none().then(|| {
            div()
                .text_size(theme.text_small)
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.accent)
                .child(self.kind)
                .into_any_element()
        });
        let meta = column()
            .children(back.or(kind))
            .child(title)
            .children(by)
            .children(introduction)
            .children(facts)
            .children(badges)
            .child(actions(window, cx).children(self.actions));
        let has_cover = !self.bare && self.portrait.is_none();
        let header = frame
            .when(self.portrait.is_some(), Styled::items_center)
            .when(open, Styled::items_start)
            .when(has_cover, |header| {
                header.child(
                    div()
                        .flex_none()
                        .rounded(theme.radius_lg)
                        .shadow(theme.shadow_cover())
                        .child(Cover::new(self.cover, size).radius(theme.radius_lg)),
                )
            })
            .children(self.portrait.map(|portrait| {
                div()
                    .flex_none()
                    .rounded_full()
                    .shadow(theme.shadow_cover())
                    .child(portrait)
            }))
            .child(meta);
        let header = beside(header, self.aside, window, cx).id(self.id);
        let title = self.title;
        self.usage.text(|| title.text().clone()).tag(header)
    }
}
