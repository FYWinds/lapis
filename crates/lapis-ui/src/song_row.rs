//! Rows for a few songs, such as the top of a chart, where a whole table would
//! be too much.

use std::rc::Rc;

use gpui::{
    App, ClickEvent, ElementId, FontWeight, IntoElement, Pixels, RenderOnce, SharedString, Window,
    div, prelude::*, px, relative,
};

use crate::floating;
use crate::marks::{self, Kept, Marks, OnDisk};
use crate::play_cover::PlayCover;
use crate::text::parts as text;
use crate::{
    ActiveTheme, Badge, ComponentMeta, ComponentUse, ContextMenu, CoverArt, Ground, Grounded, Icon,
    IconName, LinkText, Menu, Skeleton, Wording, component_meta, format,
};

static META: ComponentMeta = component_meta!("SongRow");

const GROUP: &str = "song-row";
const COVER: f32 = 44.;

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type MenuBuilder = Rc<dyn Fn(&mut Window, &mut App) -> Menu>;

/// How the position of a song on a chart has changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Move {
    Up(u32),
    Down(u32),
    Same,
    New,
}

/// Shows how the position of a song on a chart has changed.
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
            Move::New => (None, Some(text::new_on_chart().into()), theme.accent),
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

/// A row for a song. Clicking the cover plays it.
#[derive(IntoElement)]
pub struct SongRow {
    id: ElementId,
    height: f32,
    side: f32,
    loading: Option<usize>,
    rank: Option<u32>,
    cover: CoverArt,
    title: Wording,
    artists: LinkText,
    marks: Marks,
    kept: Kept,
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
    pub fn new(id: impl Into<ElementId>, title: impl Into<Wording>) -> Self {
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
            kept: Kept::default(),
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

    /// For rows that divide the available height.
    pub fn height(mut self, height: Pixels) -> Self {
        self.height = height.as_f32();
        self
    }

    /// Uses a smaller cover than [usual](Self::cover_size).
    pub fn cover_side(mut self, side: Pixels) -> Self {
        self.side = side.as_f32();
        self
    }

    /// Its position on a chart, starting at one.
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

    /// Adds a badge before the artists, with a tooltip that explains it.
    pub fn mark(mut self, mark: Badge, tip: Option<SharedString>) -> Self {
        self.marks.push((mark.small(), tip));
        self
    }

    pub fn in_cloud(mut self, cloud: bool) -> Self {
        self.kept.in_cloud = cloud;
        self
    }

    /// Shows that there is a file of the song on this computer.
    pub fn on_disk(mut self, file: Option<OnDisk>) -> Self {
        self.kept.on_disk = file;
        self
    }

    /// Marks the song as not playable, with the reason.
    pub fn blocked(mut self, why: Option<SharedString>) -> Self {
        self.blocked = why;
        self
    }

    /// Marks the current song: `true` while it is playing, `false` while paused.
    pub fn playing(mut self, playing: Option<bool>) -> Self {
        self.playing = playing;
        self
    }

    pub fn moved(mut self, moved: Option<Move>) -> Self {
        self.moved = moved;
        self
    }

    /// Text at the right end: the length of the song.
    pub fn end(mut self, end: impl Into<SharedString>) -> Self {
        self.end = end.into();
        self
    }

    pub fn menu(mut self, menu: impl Fn(&mut Window, &mut App) -> Menu + 'static) -> Self {
        self.menu = Some(Rc::new(menu));
        self
    }

    /// Plays the song, or pauses it if it is the one playing. A double click on
    /// the row does the same.
    pub fn on_play(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_play = Some(Rc::new(handler));
        self
    }
}

/// The position on a chart. The first three stand out.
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

/// Placeholder bars for a cover and two lines of text. `index` varies their
/// length.
pub(crate) fn waiting(row: gpui::Div, side: Pixels, index: usize) -> gpui::Div {
    let part = |offset: usize| 0.36 + 0.09 * ((index * 2 + offset) % 5) as f32;
    let bar = |part: f32, height: f32| Skeleton::bar(relative(part), px(height));
    let words = div()
        .flex_1()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(bar(part(0), 9.))
        .child(bar(part(3) * 0.7, 8.));
    row.child(Skeleton::new().flex_none().size(side).rounded(px(6.)))
        .child(words)
}

impl RenderOnce for SongRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let row = div()
            .w_full()
            .h(px(self.height))
            .pl(px(6.))
            .pr(px(10.))
            .flex()
            .items_center()
            .gap(px(12.));
        if let Some(index) = self.loading {
            let row = waiting(row, px(self.side), index);
            return self.usage.tag(row.into_any_element());
        }
        let menu_id = ElementId::from((self.id.clone(), "context"));
        let held = floating::is_open(&menu_id, window, cx);
        let rank = self.rank.map(|rank| place(rank, cx));
        let theme = cx.theme();
        let hover = theme.hover;
        let cover = PlayCover::new(
            self.cover,
            px(self.side),
            theme.radius_sm,
            GROUP,
            self.blocked.as_ref(),
            self.playing,
        )
        .on_play(self.on_play.clone());
        let ink = match self.playing {
            _ if self.blocked.is_some() => theme.text_tertiary,
            Some(_) => theme.accent,
            None => theme.text,
        };
        let title = self.title.clone();
        // The badges share a line with the artists; the title has its own.
        let words = div()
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
                    .children(marks::draw(self.marks, self.kept, cx))
                    .child(div().min_w_0().child(self.artists)),
            );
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
            .ground(
                Ground::new(theme.radius_md)
                    .group(GROUP)
                    .rest(held.then_some(hover))
                    .hover(hover),
            )
            .when_some(self.on_play, |row, on_play| {
                row.on_click(move |event, window, cx| {
                    if event.click_count() == 2 {
                        on_play(event, window, cx);
                    }
                })
            })
            .children(rank)
            .child(cover)
            .child(words)
            .children(self.moved.map(Moved))
            .children(end);
        let row = match self.menu {
            Some(menu) => ContextMenu::new(menu_id, row, move |window, cx| menu(window, cx))
                .into_any_element(),
            None => row.into_any_element(),
        };
        self.usage.text(|| title.text().clone()).tag(row)
    }
}
