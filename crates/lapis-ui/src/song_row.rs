//! Songs beside other things, where a whole table is too much: a few of them,
//! or the first places of a chart.

use std::rc::Rc;

use gpui::{
    App, ClickEvent, ElementId, FontWeight, IntoElement, MouseButton, Pixels, RenderOnce,
    SharedString, Window, black, div, prelude::*, px, relative, white,
};

use crate::floating;
use crate::{
    ActiveTheme, Badge, ComponentMeta, ComponentUse, ContextMenu, Cover, CoverArt, Icon, IconName,
    Levels, LinkText, Menu, Skeleton, component_meta, format, tipped,
};

static META: ComponentMeta = component_meta!("SongRow");

const GROUP: &str = "song-row";
const COVER: f32 = 44.;

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type MenuBuilder = Rc<dyn Fn(&mut Window, &mut App) -> Menu>;

/// Where a song of a chart stood before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Move {
    Up(u32),
    Down(u32),
    Same,
    New,
}

/// Up, down, the same or new: how a song came to its place on a chart.
#[derive(IntoElement)]
pub struct Moved(pub Move);

impl RenderOnce for Moved {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (icon, text, ink): (_, Option<SharedString>, _) = match self.0 {
            Move::Up(by) => (
                Some(IconName::ArrowUp),
                Some(by.to_string().into()),
                theme.accent,
            ),
            Move::Down(by) => (
                Some(IconName::ArrowDown),
                Some(by.to_string().into()),
                theme.text_tertiary,
            ),
            Move::Same => (Some(IconName::Minus), None, theme.text_tertiary),
            Move::New => (None, Some("新".into()), theme.accent),
        };
        div()
            .flex_none()
            .w(px(34.))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(1.))
            .text_size(theme.text_caption)
            .text_color(ink)
            .font_features(format::tabular())
            .children(icon.map(|icon| Icon::new(icon).size(px(11.)).color(ink)))
            .children(text)
    }
}

/// One of a few songs. Its cover plays it.
#[derive(IntoElement)]
pub struct SongRow {
    id: ElementId,
    height: f32,
    side: f32,
    loading: Option<usize>,
    rank: Option<u32>,
    cover: CoverArt,
    title: SharedString,
    artists: LinkText,
    marks: Vec<(Badge, Option<SharedString>)>,
    cloud: bool,
    greyed: bool,
    blocked: Option<SharedString>,
    playing: Option<bool>,
    moved: Option<Move>,
    end: SharedString,
    menu: Option<MenuBuilder>,
    on_play: Option<ClickHandler>,
    usage: ComponentUse,
}

impl SongRow {
    pub const HEIGHT: f32 = 56.;

    #[track_caller]
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            height: Self::HEIGHT,
            side: COVER,
            loading: None,
            rank: None,
            cover: CoverArt::default(),
            title: title.into(),
            artists: LinkText::new("artists"),
            marks: Vec::new(),
            cloud: false,
            greyed: false,
            blocked: None,
            playing: None,
            moved: None,
            end: SharedString::default(),
            menu: None,
            on_play: None,
            usage: ComponentUse::new(&META),
        }
    }

    #[track_caller]
    pub fn loading(index: usize) -> Self {
        Self {
            loading: Some(index),
            ..Self::new(("loading", index), "")
        }
    }

    pub fn cover_size() -> Pixels {
        px(COVER)
    }

    /// For rows that share out the height there is.
    pub fn height(mut self, height: Pixels) -> Self {
        self.height = height.as_f32();
        self
    }

    /// With a smaller picture than [usual](Self::cover_size).
    pub fn cover_side(mut self, side: Pixels) -> Self {
        self.side = side.as_f32();
        self
    }

    /// Its place on a chart, from one.
    pub fn rank(mut self, rank: u32) -> Self {
        self.rank = Some(rank);
        self
    }

    pub fn cover(mut self, art: impl Into<CoverArt>) -> Self {
        self.cover = art.into();
        self
    }

    pub fn artists(mut self, artists: LinkText) -> Self {
        self.artists = artists;
        self
    }

    /// A short mark before the artists, and what it means.
    pub fn mark(mut self, mark: Badge, tip: Option<SharedString>) -> Self {
        self.marks.push((mark.small(), tip));
        self
    }

    pub fn in_cloud(mut self, cloud: bool) -> Self {
        self.cloud = cloud;
        self
    }

    /// It does not play, and why.
    pub fn blocked(mut self, why: Option<SharedString>) -> Self {
        self.greyed = why.is_some();
        self.blocked = why;
        self
    }

    /// It is the current one; `moving` while that is not paused.
    pub fn playing(mut self, playing: Option<bool>) -> Self {
        self.playing = playing;
        self
    }

    pub fn moved(mut self, moved: Option<Move>) -> Self {
        self.moved = moved;
        self
    }

    /// What stands at its right end: how long it is.
    pub fn end(mut self, end: impl Into<SharedString>) -> Self {
        self.end = end.into();
        self
    }

    pub fn menu(mut self, menu: impl Fn(&mut Window, &mut App) -> Menu + 'static) -> Self {
        self.menu = Some(Rc::new(menu));
        self
    }

    /// Plays it, or pauses it where it is the one playing. A double click on
    /// the row does the same.
    pub fn on_play(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_play = Some(Rc::new(handler));
        self
    }
}

/// The number of a place on a chart. The first three stand out.
pub(crate) fn place(rank: u32, cx: &App) -> gpui::Div {
    let theme = cx.theme();
    div()
        .flex_none()
        .w(px(26.))
        .flex()
        .justify_center()
        .text_size(px(16.))
        .font_weight(FontWeight::SEMIBOLD)
        .font_features(format::tabular())
        .text_color(if rank <= 3 {
            theme.text
        } else {
            theme.text_tertiary
        })
        .child(rank.to_string())
}

/// Two lines beside a picture. The marks go before the artists are cut; the
/// name has a line of its own.
pub(crate) struct Words {
    pub title: SharedString,
    pub artists: LinkText,
    pub marks: Vec<(Badge, Option<SharedString>)>,
    pub cloud: bool,
    pub greyed: bool,
    pub lit: bool,
}

impl Words {
    fn draw(self, cx: &App) -> gpui::Div {
        let theme = cx.theme();
        let cloud = self.cloud.then(|| {
            let icon = Icon::new(IconName::Cloud)
                .size(px(13.))
                .color(theme.text_tertiary);
            tipped("cloud", "在你的云盘里", icon)
        });
        let marks = self.marks.into_iter().enumerate();
        let marks: Vec<_> = marks
            .map(|(index, (mark, tip))| match tip {
                Some(tip) => tipped(("mark", index), tip, mark).into_any_element(),
                None => mark.into_any_element(),
            })
            .collect();
        let ink = match self.lit {
            _ if self.greyed => theme.text_tertiary,
            true => theme.accent,
            false => theme.text,
        };
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(2.))
            .line_height(relative(1.4))
            .child(
                div()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(ink)
                    .child(self.title),
            )
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .text_size(theme.text_small)
                    .text_color(theme.text_tertiary)
                    .children(marks)
                    .children(cloud)
                    .child(div().min_w_0().child(self.artists)),
            )
    }
}

impl RenderOnce for SongRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let row = div()
            .relative()
            .w_full()
            .h(px(self.height))
            .pl(px(6.))
            .pr(px(10.))
            .flex()
            .items_center()
            .gap(px(12.));
        if let Some(index) = self.loading {
            let part = |offset: usize| 0.36 + 0.09 * ((index * 2 + offset) % 5) as f32;
            let bar = |part: f32, height: f32| {
                Skeleton::new()
                    .w(relative(part))
                    .h(px(height))
                    .rounded_full()
            };
            let row = row
                .child(
                    Skeleton::new()
                        .flex_none()
                        .size(px(self.side))
                        .rounded(px(6.)),
                )
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .child(bar(part(0), 9.))
                        .child(bar(part(3) * 0.7, 8.)),
                );
            return self.usage.tag(row.into_any_element());
        }
        let menu_id = ElementId::from((self.id.clone(), "context"));
        let held = floating::is_open(&menu_id, window, cx);
        let rank = self.rank.map(|rank| place(rank, cx));
        let theme = cx.theme();
        let hover = theme.hover;
        let over = || {
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded(theme.radius_sm)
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
                    Icon::new(icon).size(px(15.)).color(white()),
                ))
        });
        let levels = self.playing.map(|moving| {
            over()
                .group_hover(GROUP, |style| style.invisible())
                .child(Levels::new(px(14.), white(), moving))
        });
        let cover = div()
            .relative()
            .flex_none()
            .child(
                div()
                    .when(self.greyed, |cover| cover.opacity(0.4))
                    .child(Cover::new(self.cover, px(self.side))),
            )
            .children(levels)
            .children(play);
        let title = self.title.clone();
        let words = Words {
            title: self.title,
            artists: self.artists,
            marks: self.marks,
            cloud: self.cloud,
            greyed: self.greyed,
            lit: self.playing.is_some(),
        };
        let end = (!self.end.is_empty()).then(|| {
            div()
                .flex_none()
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .font_features(format::tabular())
                .child(self.end)
        });
        let row = row
            .id(self.id)
            .group(GROUP)
            .rounded(theme.radius_md)
            .hover(move |style| style.bg(hover))
            .when(held, |row| row.bg(hover))
            .when_some(self.on_play, |row, on_play| {
                row.on_click(move |event, window, cx| {
                    if event.click_count() == 2 {
                        on_play(event, window, cx);
                    }
                })
            })
            .children(rank)
            .child(cover)
            .child(words.draw(cx))
            .children(self.moved.map(Moved))
            .children(end);
        let row = match self.menu {
            Some(menu) => ContextMenu::new(menu_id, row, move |window, cx| menu(window, cx))
                .into_any_element(),
            None => row.into_any_element(),
        };
        self.usage.text(|| title).tag(row)
    }
}
