//! One of the first places of a chart, larger than a row.

use std::rc::Rc;

use gpui::{
    App, ClickEvent, ElementId, FontWeight, IntoElement, MouseButton, Pixels, RenderOnce,
    SharedString, Window, black, div, prelude::*, px, relative, white,
};

use crate::floating;
use crate::{
    ActiveTheme, Badge, ComponentMeta, ComponentUse, ContextMenu, Cover, CoverArt, DropdownMenu,
    Icon, IconButton, IconName, Levels, LinkText, Menu, Move, Moved, Skeleton, component_meta,
    format, tipped,
};

static META: ComponentMeta = component_meta!("PlaceCard");

const GROUP: &str = "place-card";

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type MenuBuilder = Rc<dyn Fn(&mut Window, &mut App) -> Menu>;

/// How large it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PlaceSize {
    /// The first place, larger than the other two.
    First,
    Other,
    /// All of them alike, for less room.
    Small,
    /// The words under a cover this wide.
    Below(Pixels),
}

impl PlaceSize {
    pub fn cover(self) -> Pixels {
        match self {
            Self::First => px(124.),
            Self::Other => px(92.),
            Self::Small => px(72.),
            Self::Below(width) => width,
        }
    }

    fn padding(self) -> f32 {
        match self {
            Self::First | Self::Other => 12.,
            Self::Small | Self::Below(_) => 10.,
        }
    }
}

#[derive(IntoElement)]
pub struct PlaceCard {
    id: ElementId,
    rank: u32,
    size: PlaceSize,
    loading: bool,
    cover: CoverArt,
    title: SharedString,
    artists: LinkText,
    marks: Vec<(Badge, Option<SharedString>)>,
    blocked: Option<SharedString>,
    playing: Option<bool>,
    moved: Option<Move>,
    liked: bool,
    like: Option<ClickHandler>,
    menu: Option<MenuBuilder>,
    on_play: Option<ClickHandler>,
    usage: ComponentUse,
}

impl PlaceCard {
    #[track_caller]
    pub fn new(
        id: impl Into<ElementId>,
        rank: u32,
        size: PlaceSize,
        title: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            rank,
            size,
            loading: false,
            cover: CoverArt::default(),
            title: title.into(),
            artists: LinkText::new("artists"),
            marks: Vec::new(),
            blocked: None,
            playing: None,
            moved: None,
            liked: false,
            like: None,
            menu: None,
            on_play: None,
            usage: ComponentUse::new(&META),
        }
    }

    #[track_caller]
    pub fn loading(rank: u32, size: PlaceSize) -> Self {
        Self {
            loading: true,
            ..Self::new(("loading", u64::from(rank)), rank, size, "")
        }
    }

    pub fn cover(mut self, art: impl Into<CoverArt>) -> Self {
        self.cover = art.into();
        self
    }

    pub fn artists(mut self, artists: LinkText) -> Self {
        self.artists = artists;
        self
    }

    pub fn mark(mut self, mark: Badge, tip: Option<SharedString>) -> Self {
        self.marks.push((mark.small(), tip));
        self
    }

    pub fn blocked(mut self, why: Option<SharedString>) -> Self {
        self.blocked = why;
        self
    }

    pub fn playing(mut self, playing: Option<bool>) -> Self {
        self.playing = playing;
        self
    }

    pub fn moved(mut self, moved: Option<Move>) -> Self {
        self.moved = moved;
        self
    }

    pub fn on_like(
        mut self,
        liked: bool,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.liked = liked;
        self.like = Some(Rc::new(handler));
        self
    }

    pub fn menu(mut self, menu: impl Fn(&mut Window, &mut App) -> Menu + 'static) -> Self {
        self.menu = Some(Rc::new(menu));
        self
    }

    pub fn on_play(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_play = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for PlaceCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let menu_id = ElementId::from((self.id.clone(), "context"));
        let more_id = ElementId::from((self.id.clone(), "more"));
        let held =
            floating::is_open(&menu_id, window, cx) || floating::is_open(&more_id, window, cx);
        let theme = cx.theme();
        let (size, side) = (self.size, self.size.cover());
        let below = matches!(size, PlaceSize::Below(_));
        let is_first = size == PlaceSize::First;
        let card = div()
            .relative()
            .size_full()
            .min_w_0()
            .p(px(size.padding()))
            .flex()
            .rounded(theme.radius_lg)
            .bg(theme.ink(0.04))
            .map(|card| {
                if below {
                    card.flex_col().gap(px(6.))
                } else {
                    let gap = if size == PlaceSize::Small { 12. } else { 14. };
                    card.items_center().gap(px(gap))
                }
            });
        if self.loading {
            let bar = |part: f32, height: f32| {
                Skeleton::new()
                    .w(relative(part))
                    .h(px(height))
                    .rounded_full()
            };
            let words = div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .when(!below, |words| words.flex_1())
                .when(below, |words| words.pt(px(8.)).pb(px(6.)))
                .child(bar(0.7, 11.))
                .child(bar(0.45, 9.));
            let cover = Skeleton::new()
                .flex_none()
                .size(side)
                .rounded(theme.radius_md);
            return self
                .usage
                .tag(card.child(cover).child(words).into_any_element());
        }

        let over = || {
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded(theme.radius_md)
                .bg(black().opacity(0.45))
        };
        let (icon, tip) = match (&self.blocked, self.playing) {
            (Some(why), _) => (IconName::Ban, why.clone()),
            (None, Some(true)) => (IconName::PauseFilled, "暂停".into()),
            _ => (IconName::PlayFilled, "播放".into()),
        };
        let play = self.on_play.clone().map(|on_play| {
            over()
                .id("play")
                .invisible()
                .group_hover(GROUP, |style| style.visible())
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |event, window, cx| {
                    cx.stop_propagation();
                    on_play(event, window, cx);
                })
                .child(tipped(
                    "play-tip",
                    tip,
                    Icon::new(icon).size(px(20.)).color(white()),
                ))
        });
        let levels = self.playing.map(|moving| {
            over()
                .group_hover(GROUP, |style| style.invisible())
                .child(Levels::new(px(18.), white(), moving))
        });
        let is_greyed = self.blocked.is_some();
        let picture = Cover::new(self.cover, side).radius(theme.radius_md);
        let cover = div()
            .relative()
            .flex_none()
            .child(div().when(is_greyed, |it| it.opacity(0.4)).child(picture))
            .children(levels)
            .children(play);

        // Both show under the pointer; a heart that is given always does.
        let quiet = |shown: bool, button: gpui::AnyElement| {
            div()
                .when(!shown && !held, |button| {
                    button
                        .invisible()
                        .group_hover(GROUP, |style| style.visible())
                })
                .child(button)
        };
        let like = self.like.map(|like| {
            let (icon, tip) = if self.liked {
                (IconName::HeartFilled, "取消喜欢")
            } else {
                (IconName::Heart, "喜欢")
            };
            let button = IconButton::new("like", icon)
                .size(px(28.))
                .icon_size(px(15.))
                .tooltip(tip)
                .when(self.liked, |button| button.color(theme.accent))
                .on_click(move |event, window, cx| like(event, window, cx));
            quiet(self.liked, button.into_any_element())
        });
        let has_more = matches!(size, PlaceSize::First | PlaceSize::Other);
        let more = self.menu.clone().filter(|_| has_more).map(|menu| {
            let button = IconButton::new("more-button", IconName::Ellipsis)
                .size(px(28.))
                .icon_size(px(15.))
                .tooltip("更多");
            let menu = DropdownMenu::new(more_id, button, move |window, cx| menu(window, cx));
            quiet(false, menu.into_any_element())
        });
        let (number, row) = match size {
            PlaceSize::First => (38., 38.),
            PlaceSize::Other => (26., 34.),
            _ => (22., 28.),
        };
        let head = div()
            .min_h(px(row))
            .mr(px(-4.))
            .flex()
            .items_center()
            .child(
                div()
                    .flex_none()
                    .text_size(px(number))
                    .line_height(relative(1.))
                    .font_weight(FontWeight::BOLD)
                    .font_features(format::tabular())
                    .child(self.rank.to_string()),
            )
            .children(self.moved.map(Moved))
            .child(div().flex_1())
            .children(like)
            .children(more);
        let marks = self.marks.into_iter().enumerate();
        let marks: Vec<_> = marks
            .map(|(index, (mark, tip))| match tip {
                Some(tip) => tipped(("mark", index), tip, mark).into_any_element(),
                None => mark.into_any_element(),
            })
            .collect();
        let ink = match self.playing {
            _ if is_greyed => theme.text_tertiary,
            Some(_) => theme.accent,
            None => theme.text,
        };
        let title = self.title.clone();
        let words = div()
            .min_w_0()
            .when(!below, |words| words.flex_1())
            .flex()
            .flex_col()
            .line_height(relative(1.4))
            .child(head)
            .child(
                div()
                    .when(is_first, |name| name.text_size(theme.text_emphasis))
                    .font_weight(if is_first {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(ink)
                    .line_clamp(2)
                    .text_ellipsis()
                    .child(self.title),
            )
            .child(
                div()
                    .mt(px(2.))
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .text_size(theme.text_small)
                    .text_color(theme.text_secondary)
                    .children(marks)
                    .child(div().min_w_0().truncate().child(self.artists)),
            );
        let hover = theme.ink(0.07);
        let card = card
            .id(self.id)
            .group(GROUP)
            .hover(move |style| style.bg(hover))
            .when(held, |card| card.bg(hover))
            .when_some(self.on_play, |card, on_play| {
                card.on_click(move |event, window, cx| {
                    if event.click_count() == 2 {
                        on_play(event, window, cx);
                    }
                })
            })
            .child(cover)
            .child(words);
        let card = match self.menu {
            Some(menu) => ContextMenu::new(menu_id, card, move |window, cx| menu(window, cx))
                .into_any_element(),
            None => card.into_any_element(),
        };
        self.usage.text(|| title).tag(card)
    }
}
