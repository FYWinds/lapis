//! What stands in the tiles. Every kind can be drawn at all three sizes, so
//! wherever two of them trade places all tiles are full.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, App, Corners, Div, Effect, Entity, FontWeight, IntoElement, SharedString,
    WeakEntity, Window, div, prelude::*, px, relative, with_effect,
};
use lapis_model::{
    Album, AlbumId, Artwork, ChartEntry, Episode, HomeKind, LastRank, Origin, PlaylistId, Scene,
    Song, SongId, Track,
};
use lapis_player::queue::Source;
use lapis_store::HomeTile;
use lapis_ui::format::{Calendar, length, thousands};
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, Cover, CoverArt, DropdownMenu, Icon, IconButton, IconName,
    Levels, Moved, PlayButton, ProgressRing, Skeleton, SongRow, menu_is_open, tipped,
};

use super::places::Size;
use super::{Period, Today};
use crate::asked::Asked;
use crate::pages::home::data::{DAYS, HomeData};
use crate::pages::home::going::{self, Left};
use crate::pages::home::item::{self, Play};
use crate::route::Route;
use crate::services::services;
use crate::song_rows::{Group, moved};
use crate::things::{self, Kind, Summary, Thing};
use crate::{
    account, artwork, days, episodes, listened, login, navigator, roaming, song_actions,
    song_marks, words,
};

/// Shows what only shows under the pointer.
pub const GROUP: &str = "tile";

/// What stands in a place: what the user put there, or what lends itself while
/// that needs an account or the network.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tile {
    Own(HomeTile),
    SignIn,
    Downloads,
    /// An album of which something was downloaded.
    Kept(AlbumId),
}

/// The kinds one can choose from, what each is called and what is said of it.
pub const KINDS: [(HomeTile, IconName, &str, &str); 9] = [
    (
        HomeTile::Daily,
        IconName::CalendarDays,
        "每日推荐",
        "每天 30 首",
    ),
    (
        HomeTile::Roam,
        IconName::Radio,
        "私人漫游",
        "一首接一首，不合适就跳过",
    ),
    (
        HomeTile::Resume,
        IconName::History,
        "继续听",
        "没放完的专辑、歌单和播客",
    ),
    (
        HomeTile::TopChart,
        IconName::Trophy,
        "榜单第一名",
        "谁升到了第一",
    ),
    (
        HomeTile::NewReleases,
        IconName::Disc,
        "今天发行",
        "今天出的新专辑",
    ),
    (
        HomeTile::Week,
        IconName::Chart,
        "近 7 天",
        "听了多久，哪天听得最多",
    ),
    (
        HomeTile::Podcasts,
        IconName::Podcast,
        "播客更新",
        "订阅的播客出的新一期",
    ),
    (
        HomeTile::Playlist(PlaylistId(0)),
        IconName::ListMusic,
        "一个歌单",
        "把常听的歌单放在这里",
    ),
    (
        HomeTile::Local,
        IconName::HardDrive,
        "本地音乐",
        "这台电脑上的歌",
    ),
];

/// A picture and a name for it, where it is not drawn itself.
pub fn sign(tile: Tile, data: &HomeData, cx: &App) -> (IconName, SharedString) {
    let named = |title: Option<Arc<str>>, other: &'static str| match title {
        Some(title) => title.into(),
        None => SharedString::from(other),
    };
    match tile {
        Tile::Own(HomeTile::Playlist(id)) => {
            let title = playlist_title(id, data, cx);
            (IconName::ListMusic, named(title, "歌单"))
        }
        Tile::Own(HomeTile::Chart(id)) => {
            let title = playlist_title(id, data, cx);
            (IconName::Trophy, named(title, "榜单"))
        }
        Tile::Own(tile) => {
            let kind = KINDS.iter().find(|kind| kind.0 == tile);
            kind.map_or((IconName::Disc, "".into()), |kind| (kind.1, kind.2.into()))
        }
        Tile::SignIn => (IconName::CircleUser, "登录".into()),
        Tile::Downloads => (IconName::Download, "下载好的歌".into()),
        Tile::Kept(_) => (IconName::Disc, "专辑".into()),
    }
}

fn playlist_title(id: PlaylistId, data: &HomeData, cx: &App) -> Option<Arc<str>> {
    let library = services(cx).library.read(cx);
    if let Some(playlist) = library.playlist(id) {
        return Some(playlist.title.clone());
    }
    let groups = data.groups(cx);
    let mut charts = groups.iter().flat_map(|group| &group.charts);
    if let Some(chart) = charts.find(|chart| chart.id == id) {
        return Some(chart.title.clone());
    }
    let cards = data.cards(cx);
    let card = cards.iter().find(|card| card.id == id);
    card.map(|card| card.title.clone())
        .or_else(|| Some(data.playlist_now(id, cx)?.summary.title.clone()))
}

/// Where a tile leads, and what of it can be pinned.
pub fn leads(tile: Tile, data: &HomeData, cx: &App) -> (Option<Route>, Option<lapis_store::Pin>) {
    use lapis_store::Pin;
    match tile {
        Tile::Own(HomeTile::Daily) => (Some(Route::Daily), Some(Pin::Daily)),
        Tile::Own(HomeTile::Roam) => (Some(Route::Roam), Some(Pin::Roam)),
        Tile::Own(HomeTile::Resume) => (Some(Route::Recent), Some(Pin::Recent)),
        Tile::Own(HomeTile::Week) => (Some(Route::Recent), Some(Pin::Recent)),
        Tile::Own(HomeTile::Podcasts) => (Some(Route::Podcasts), Some(Pin::Podcasts)),
        Tile::Own(HomeTile::Local) => (Some(Route::Local), Some(Pin::Local)),
        Tile::Own(HomeTile::Playlist(id)) => (Some(Route::Playlist(id)), Some(Pin::Playlist(id))),
        Tile::Own(HomeTile::Chart(id)) => (Some(Route::Chart(id)), Some(Pin::Chart(id))),
        Tile::Own(HomeTile::TopChart) => match top_chart(data, cx) {
            Some(id) => (Some(Route::Chart(id)), Some(Pin::Chart(id))),
            None => (None, None),
        },
        Tile::Own(HomeTile::NewReleases) => (None, None),
        Tile::Downloads => (Some(Route::Downloads), None),
        Tile::Kept(id) => (Some(Route::Album(id)), Some(Pin::Album(id))),
        Tile::SignIn => (None, None),
    }
}

fn top_chart(data: &HomeData, cx: &App) -> Option<PlaylistId> {
    let groups = data.groups(cx);
    let chart = groups.iter().flat_map(|group| &group.charts).next()?;
    Some(chart.id)
}

/// The place a tile is drawn in.
pub struct Frame {
    pub size: Size,
    pub w: f32,
    pub h: f32,
    pub slot: usize,
    pub data: Entity<HomeData>,
    pub today: WeakEntity<Today>,
    pub offline: bool,
    /// Which of the new albums is shown.
    pub release: usize,
}

/// What is in it, and whether what plays is from it.
pub struct Drawn {
    pub inside: AnyElement,
    pub playing: Option<bool>,
}

fn drawn(inside: impl IntoElement, playing: Option<bool>) -> Drawn {
    Drawn {
        inside: inside.into_any_element(),
        playing,
    }
}

/// How asking for something went.
enum Case<T> {
    There(T),
    Coming,
    Failed,
}

fn case<T: Clone + Send + 'static>(asked: &Entity<Asked<T>>, cx: &App) -> Case<T> {
    let load = asked.read(cx).load();
    match (load.value(), load.error()) {
        (Some(value), _) => Case::There(value.clone()),
        (None, Some(_)) => Case::Failed,
        (None, None) => Case::Coming,
    }
}

type Retry = Rc<dyn Fn(&mut App)>;

fn again<T: Clone + Send + 'static>(asked: Entity<Asked<T>>) -> Retry {
    Rc::new(move |cx| asked.update(cx, |asked, cx| asked.again(cx)))
}

// Pieces.

struct Head {
    title: SharedString,
    to: Option<Route>,
    count: Option<String>,
    playing: Option<bool>,
    tools: Vec<AnyElement>,
    /// Over the words of a wide tile, where the name is what counts.
    is_quiet: bool,
}

impl Head {
    fn new(title: impl Into<SharedString>, to: Option<Route>) -> Self {
        Self {
            title: title.into(),
            to,
            count: None,
            playing: None,
            tools: Vec::new(),
            is_quiet: false,
        }
    }

    fn count(mut self, count: impl Into<Option<String>>) -> Self {
        self.count = count.into();
        self
    }

    fn playing(mut self, playing: Option<bool>) -> Self {
        self.playing = playing;
        self
    }

    fn tool(mut self, tool: impl IntoElement) -> Self {
        self.tools.push(tool.into_any_element());
        self
    }

    fn quiet(mut self) -> Self {
        self.is_quiet = true;
        self
    }

    fn draw(self, frame: &Frame, cx: &App) -> Div {
        let theme = cx.theme();
        let (text, tertiary) = (theme.text, theme.text_tertiary);
        let words = div().min_w_0().truncate().child(self.title);
        let title = div()
            .id("tile-title")
            .group("tile-title")
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(1.))
            .map(|title| {
                if self.is_quiet {
                    title
                        .text_size(theme.text_small)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_secondary)
                } else {
                    title.font_weight(FontWeight::SEMIBOLD)
                }
            })
            .child(words)
            .when_some(self.to, |title, to| {
                title
                    .cursor_pointer()
                    .on_click(move |_, _, cx| navigator::go(to, cx))
                    .child(
                        div()
                            .flex_none()
                            .relative()
                            .group_hover("tile-title", |style| style.left(px(2.)))
                            .child(
                                Icon::new(IconName::ChevronRight)
                                    .size(px(13.))
                                    .color(tertiary)
                                    .hovered("tile-title", text),
                            ),
                    )
            });
        let count = self.count.map(|count| {
            div()
                .flex_none()
                .text_size(theme.text_small)
                .text_color(tertiary)
                .child(count)
        });
        let levels = (self.playing)
            .map(|moving| Levels::new(px(12.), theme.accent, moving).into_any_element());
        let (high, below) = match (self.is_quiet, frame.size) {
            (true, _) => (24., 2.),
            (_, Size::Wide) => (24., 4.),
            _ => (28., 6.),
        };
        div()
            .flex_none()
            .h(px(high))
            .mb(px(below))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(title)
            .children(count)
            .children(levels)
            .child(div().flex_1())
            .child(div().mr(px(-4.)).child(more(frame, cx)))
            .children(self.tools)
    }
}

/// The three dots, which wait for the pointer.
fn more(frame: &Frame, cx: &App) -> Div {
    let id = ("tile-more", frame.slot);
    let is_open = menu_is_open(&id.into(), cx);
    let (today, slot) = (frame.today.clone(), frame.slot);
    let button = IconButton::new("more-button", IconName::Ellipsis)
        .size(px(28.))
        .icon_size(px(15.))
        .tooltip("更多");
    div()
        .flex_none()
        .when(!is_open, |more| {
            more.invisible().group_hover(GROUP, |style| style.visible())
        })
        .child(DropdownMenu::new(id, button, move |_, cx| {
            Today::menu(&today, slot, cx)
        }))
}

fn play_button(play: &Play, cx: &App) -> PlayButton {
    let (playing, played) = (play.playing(cx), play.clone());
    PlayButton::new("tile-play", 28., move |_, _, cx| played.toggle(cx))
        .still()
        .plain()
        .playing(playing == Some(true))
}

fn over_button(play: &Play, cx: &App) -> Div {
    let (playing, played) = (play.playing(cx), play.clone());
    div().absolute().right(px(8.)).bottom(px(8.)).child(
        PlayButton::new("tile-play", 36., move |_, _, cx| played.toggle(cx))
            .still()
            .playing(playing == Some(true)),
    )
}

fn inside() -> Div {
    div()
        .absolute()
        .inset_0()
        .px(px(14.))
        .py(px(12.))
        .flex()
        .flex_col()
}

fn sub(cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex_none()
        .min_w_0()
        .mt(px(1.))
        .text_size(theme.text_small)
        .line_height(relative(1.45))
        .text_color(theme.text_secondary)
}

fn dim(text: impl Into<SharedString>, cx: &App) -> Div {
    let text: SharedString = text.into();
    sub(cx)
        .mt(px(0.))
        .flex_shrink(1.)
        .truncate()
        .text_color(cx.theme().text_tertiary)
        .child(text)
}

/// Who sings it, after what there is to know about playing it.
fn about(song: &Song, cx: &App) -> Div {
    let marks = song_marks::marks_without_quality(song).enumerate();
    let marks = marks.map(|(at, (mark, tip))| {
        let mark = mark.small();
        match tip {
            Some(tip) => tipped(("mark", at), tip, mark).into_any_element(),
            None => mark.into_any_element(),
        }
    });
    sub(cx)
        .flex()
        .items_center()
        .gap(px(5.))
        .children(marks)
        .child(
            div()
                .min_w_0()
                .truncate()
                .child(song_marks::artists(&song.artists)),
        )
}

/// The name of what is in it. It takes a second line where that helps.
fn name(text: impl Into<SharedString>, to: Option<Route>, lit: bool, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    div()
        .id("tile-name")
        .flex_none()
        .min_w_0()
        .font_weight(FontWeight::MEDIUM)
        .line_height(relative(1.4))
        .line_clamp(2)
        .text_ellipsis()
        .when(lit, |name| name.text_color(theme.accent))
        .when_some(to, |name, to| {
            name.cursor_pointer()
                .hover(|style| style.underline())
                .on_click(move |_, _, cx| navigator::go(to, cx))
        })
        .child(text.into())
}

/// Songs that fill what is left of a large tile.
fn rows(
    group: &Group,
    frame: &Frame,
    taken: f32,
    edit: impl Fn(usize, SongRow) -> SongRow,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let room = frame.h - 58. - taken;
    let count = ((room / 50.).floor() as usize).clamp(1, group.picks.len().max(1));
    let each = (room / count as f32).min(62.);
    let is_narrow = frame.w <= 230.;
    let rows: Vec<_> = (0..count.min(group.picks.len()))
        .map(|at| {
            let row = group.row(at, window, cx);
            let row = row.height(px(each)).cover_side(px(40.));
            edit(at, if is_narrow { row.end("") } else { row })
        })
        .collect();
    div().ml(px(-6.)).mr(px(-8.)).children(rows)
}

fn pending_rows(frame: &Frame, taken: f32) -> Div {
    let room = frame.h - 58. - taken;
    let count = ((room / 50.).floor() as usize).max(1);
    let each = (room / count as f32).min(62.);
    let rows = (0..count).map(|at| SongRow::loading(at).height(px(each)).cover_side(px(40.)));
    div().ml(px(-6.)).mr(px(-8.)).children(rows)
}

/// A picture to the edges of a wide tile, and words beside it.
struct Wide {
    artwork: (Artwork, u64),
    open: Option<Route>,
    head: Head,
    name: SharedString,
    to: Option<Route>,
    about: AnyElement,
    foot: Option<AnyElement>,
    corner: Option<&'static str>,
    tip: Option<SharedString>,
    play: Option<Play>,
}

impl Wide {
    fn draw(self, frame: &Frame, window: &mut Window, cx: &mut App) -> AnyElement {
        let wide = frame.h.min(frame.w - 148.).max(40.);
        let side = wide.max(frame.h);
        let (artwork, seed) = &self.artwork;
        let cover = artwork::cover(artwork, *seed, px(side), window, cx);
        let lit = self
            .play
            .as_ref()
            .is_some_and(|it| it.playing(cx).is_some());
        let play = self.play.as_ref().map(|play| over_button(play, cx));
        let theme = cx.theme();
        let radius = theme.radius_lg;
        let corner = self.corner.map(|text| {
            div()
                .absolute()
                .left(px(6.))
                .top(px(6.))
                .h(px(20.))
                .px(px(8.))
                .flex()
                .items_center()
                .rounded_full()
                .bg(gpui::black().opacity(0.55))
                .text_size(theme.text_caption)
                .text_color(gpui::white())
                .child(text)
        });
        let picture = div()
            .relative()
            .w(px(wide))
            .h(px(frame.h))
            .overflow_hidden()
            .child(
                div()
                    .absolute()
                    .left(px((wide - side) / 2.))
                    .top(px((frame.h - side) / 2.))
                    .child(Cover::new(cover, px(side)).radius(px(0.))),
            );
        let picture = with_effect(
            picture,
            Effect::new().clip(Corners {
                top_left: radius,
                bottom_left: radius,
                ..Corners::default()
            }),
        );
        let picture = div()
            .id("tile-picture")
            .relative()
            .flex_none()
            .when_some(self.open, |picture, open| {
                picture
                    .cursor_pointer()
                    .on_click(move |_, _, cx| navigator::go(open, cx))
            })
            .child(picture)
            .children(corner)
            .children(play);
        let foot = self.foot.map(|foot| {
            div()
                .flex_none()
                .min_h(px(28.))
                .flex()
                .items_center()
                .child(foot)
        });
        let words = div()
            .size_full()
            .pt(px(10.))
            .pr(px(12.))
            .pb(px(8.))
            .pl(px(14.))
            .flex()
            .flex_col()
            .child(self.head.quiet().draw(frame, cx))
            .child(name(self.name, self.to, lit, cx))
            .child(self.about)
            .child(div().flex_1())
            .children(foot);
        let words = match self.tip {
            Some(tip) => tipped("tile-words", tip, words).into_any_element(),
            None => words.into_any_element(),
        };
        div()
            .absolute()
            .inset_0()
            .flex()
            .child(picture)
            .child(div().flex_1().min_w_0().h_full().child(words))
            .into_any_element()
    }
}

/// A small picture, the button that plays it, and two lines.
struct Small {
    artwork: (Artwork, u64),
    open: Option<Route>,
    name: SharedString,
    to: Option<Route>,
    about: SharedString,
    lit: bool,
    /// Beside the picture, the last one at the edge.
    buttons: Vec<AnyElement>,
}

impl Small {
    fn draw(self, frame: &Frame, window: &mut Window, cx: &mut App) -> AnyElement {
        let beside = 72. + 32. * (self.buttons.len().saturating_sub(1)) as f32;
        let side = (frame.h - 88.).min(frame.w - beside).clamp(40., 96.);
        let (artwork, seed) = &self.artwork;
        let cover = artwork::cover(artwork, *seed, px(side), window, cx);
        let theme = cx.theme();
        let radius = theme.radius_md;
        let picture = div()
            .id("tile-picture")
            .flex_none()
            .when_some(self.open, |picture, open| {
                picture
                    .cursor_pointer()
                    .on_click(move |_, _, cx| navigator::go(open, cx))
            })
            .child(Cover::new(cover, px(side)).radius(radius));
        let ground = theme.over_window(0.09);
        inside()
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(4.))
                    .child(picture)
                    .child(div().flex_1())
                    .children(self.buttons),
            )
            .child(div().flex_1())
            .child(name(self.name, self.to, self.lit, cx))
            .child(sub(cx).line_clamp(2).text_ellipsis().child(self.about))
            .child(
                more(frame, cx)
                    .absolute()
                    .right(px(8.))
                    .bottom(px(8.))
                    .rounded_full()
                    .bg(ground),
            )
            .into_any_element()
    }
}

/// How far something was heard, around the button that goes on with it.
fn ring(
    id: usize,
    part: f32,
    side: f32,
    playing: Option<bool>,
    tip: &'static str,
    act: impl Fn(&mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let (icon, tip) = match playing {
        Some(true) => (IconName::PauseFilled, "暂停"),
        _ => (IconName::PlayFilled, tip),
    };
    let text = cx.theme().text;
    let face = div()
        .relative()
        .size(px(side))
        .flex()
        .items_center()
        .justify_center()
        .child(
            div().absolute().inset_0().child(
                ProgressRing::new(("part", id), part, px(side))
                    .thickness(2.)
                    .quiet(playing.is_none()),
            ),
        )
        .child(Icon::new(icon).size(px((side * 0.37).round())).color(text));
    div()
        .id(("go", id))
        .flex_none()
        .rounded_full()
        .cursor_pointer()
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            act(cx);
        })
        .child(tipped(("go-tip", id), tip, face))
        .into_any_element()
}

/// A row that goes on where it was left.
struct Go {
    cover: CoverArt,
    title: SharedString,
    note: SharedString,
    part: f32,
    playing: Option<bool>,
    tip: &'static str,
    /// It cannot be heard now.
    is_away: bool,
    act: Rc<dyn Fn(&mut App)>,
}

impl Go {
    fn draw(self, at: usize, frame: &Frame, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let hover = theme.hover;
        let is_wide = frame.size == Size::Wide;
        let side = go_cover(frame);
        let act = self.act.clone();
        let button = (!self.is_away).then(|| {
            let press = self.act.clone();
            ring(
                at,
                self.part,
                30.,
                self.playing,
                self.tip,
                move |cx| press(cx),
                cx,
            )
        });
        let words = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .line_height(relative(1.4))
            .child(
                div()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .when(self.playing.is_some(), |it| it.text_color(theme.accent))
                    .child(self.title),
            )
            .child(
                div()
                    .truncate()
                    .text_size(theme.text_small)
                    .text_color(theme.text_secondary)
                    .child(self.note),
            );
        div()
            .id(("go-row", at))
            .h(px(if is_wide { 44. } else { 52. }))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(10.))
            .rounded(theme.radius_md)
            .map(|row| {
                if self.is_away {
                    row.opacity(0.45)
                } else {
                    row.cursor_pointer()
                        .hover(move |style| style.bg(hover))
                        .on_click(move |_, _, cx| act(cx))
                }
            })
            .child(Cover::new(self.cover, side))
            .child(words)
            .children(button)
            .into_any_element()
    }
}

fn go_cover(frame: &Frame) -> gpui::Pixels {
    px(if frame.size == Size::Wide { 34. } else { 40. })
}

/// How many of them there is room for.
fn go_count(frame: &Frame) -> usize {
    match frame.size {
        Size::Large => ((frame.h - 58.) / 52.).floor() as usize,
        _ => (((frame.h - 50.) / 44.).floor() as usize).max(2),
    }
}

fn go_list(rows: Vec<AnyElement>, frame: &Frame) -> Div {
    let list = div()
        .flex_1()
        .min_h_0()
        .mx(px(-8.))
        .mb(px(-6.))
        .flex()
        .flex_col();
    if frame.size == Size::Wide {
        list.justify_around().children(rows)
    } else {
        list.gap(px(4.)).children(rows)
    }
}

/// In place of what is not there.
fn quiet(
    head: Head,
    icon: IconName,
    text: &'static str,
    retry: Option<Retry>,
    frame: &Frame,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let retry = retry.map(|retry| {
        Button::new("tile-retry", "重试")
            .small()
            .on_click(move |_, _, cx| retry(cx))
    });
    let sign = (frame.size != Size::Small)
        .then(|| Icon::new(icon).size(px(18.)).color(theme.text_tertiary));
    let body = div()
        .flex_1()
        .min_h_0()
        .flex()
        .text_size(theme.text_small)
        .line_height(relative(1.5))
        .text_color(theme.text_secondary)
        .map(|body| match frame.size {
            Size::Large => body.flex_col().items_center().justify_center().gap(px(8.)),
            Size::Wide => body.items_center().justify_center().gap(px(10.)),
            Size::Small => body.flex_col().items_start().justify_end().gap(px(8.)),
        })
        .children(sign)
        .child(text)
        .children(retry);
    inside()
        .child(head.draw(frame, cx))
        .child(body)
        .into_any_element()
}

fn failed(head: Head, retry: Retry, frame: &Frame, cx: &App) -> Drawn {
    if frame.offline {
        let icon = IconName::WifiOff;
        return drawn(quiet(head, icon, "连上网才有", None, frame, cx), None);
    }
    let icon = IconName::CircleAlert;
    drawn(
        quiet(head, icon, "没能加载出来", Some(retry), frame, cx),
        None,
    )
}

/// What stands there while nothing is known.
fn pending(shape: Shape, frame: &Frame) -> Drawn {
    let bar =
        |wide: gpui::DefiniteLength, high: f32| Skeleton::new().w(wide).h(px(high)).rounded_full();
    let head = || {
        div()
            .flex_none()
            .h(px(28.))
            .mb(px(6.))
            .flex()
            .items_center()
            .child(bar(px(64.).into(), 10.))
    };
    let block = |side: f32, radius: f32| {
        Skeleton::new()
            .flex_none()
            .size(px(side))
            .rounded(px(radius))
    };
    let lines = |first: f32, second: f32| {
        div()
            .flex()
            .flex_col()
            .gap(px(9.))
            .child(bar(relative(first), 10.))
            .child(bar(relative(second), 8.))
    };
    let body = match (frame.size, shape) {
        (Size::Small, _) => {
            let side = (frame.h - 88.).min(frame.w - 72.).clamp(40., 96.);
            inside()
                .child(block(side, 8.))
                .child(div().flex_1())
                .child(lines(0.8, 0.55))
        }
        (Size::Large, Shape::One) => {
            let side = (frame.h - 112.).min(frame.w - 76.);
            inside()
                .child(head())
                .child(block(side, 8.))
                .child(div().flex_1())
                .child(lines(0.6, 0.38))
        }
        (Size::Large, _) => inside().child(head()).child(pending_rows(frame, 0.)),
        (Size::Wide, Shape::Rows) => {
            let row = |first: f32| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(block(34., 6.))
                    .child(div().flex_1().child(lines(first, 0.4)))
            };
            inside().child(head()).child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .justify_around()
                    .child(row(0.7))
                    .child(row(0.56)),
            )
        }
        (Size::Wide, _) => {
            let wide = frame.h.min(frame.w - 148.).max(40.);
            let picture = Skeleton::new()
                .flex_none()
                .w(px(wide))
                .h_full()
                .rounded_l(px(12.));
            let words = div()
                .flex_1()
                .px(px(14.))
                .py(px(10.))
                .child(head())
                .child(lines(0.8, 0.5));
            div()
                .absolute()
                .inset_0()
                .flex()
                .child(picture)
                .child(words)
        }
    };
    drawn(body, None)
}

/// What a tile looks like once it is there.
#[derive(Clone, Copy)]
enum Shape {
    Songs,
    /// One song at a time.
    One,
    /// Things to go on with.
    Rows,
}

// The kinds.

pub fn draw(tile: Tile, period: Period, frame: &Frame, window: &mut Window, cx: &mut App) -> Drawn {
    match tile {
        Tile::Own(HomeTile::Daily) => daily(frame, window, cx),
        Tile::Own(HomeTile::Roam) => roam(frame, window, cx),
        Tile::Own(HomeTile::Resume) => resume(period, frame, window, cx),
        Tile::Own(HomeTile::NewReleases) => releases(frame, window, cx),
        Tile::Own(HomeTile::TopChart) => {
            let charts = frame.data.update(cx, |data, cx| data.charts(cx));
            let head = Head::new("榜单第一名", Some(Route::Charts));
            match case(&charts, cx) {
                Case::Coming => pending(Shape::Songs, frame),
                Case::Failed => failed(head, again(charts), frame, cx),
                Case::There(_) => match top_chart(frame.data.read(cx), cx) {
                    Some(id) => chart(id, frame, window, cx),
                    None => {
                        let text = "现在没有榜单";
                        let icon = IconName::Trophy;
                        drawn(quiet(head, icon, text, None, frame, cx), None)
                    }
                },
            }
        }
        Tile::Own(HomeTile::Chart(id)) => {
            frame.data.update(cx, |data, cx| data.charts(cx));
            chart(id, frame, window, cx)
        }
        Tile::Own(HomeTile::Playlist(id)) => playlist(id, frame, window, cx),
        Tile::Own(HomeTile::Podcasts) => podcasts(frame, window, cx),
        Tile::Own(HomeTile::Week) => week(frame, window, cx),
        Tile::Own(HomeTile::Local) => local(frame, window, cx),
        Tile::Downloads => downloads(frame, window, cx),
        Tile::Kept(id) => kept(id, frame, window, cx),
        Tile::SignIn => sign_in(cx),
    }
}

/// Songs that are there as a whole.
struct Set {
    title: &'static str,
    route: Route,
    count: String,
    group: Group,
    /// Of the first song, in a wide tile.
    foot: Option<SharedString>,
}

impl Set {
    fn draw(self, frame: &Frame, window: &mut Window, cx: &mut App) -> Drawn {
        let play = Play::Group(self.group.clone());
        let playing = play.playing(cx);
        let first = self.group.picks[0].clone();
        let artwork = match first.track {
            Track::File(id) => (Artwork::File(id), id.0),
            _ => (first.song.album.artwork.clone(), first.song.album.id.0),
        };
        let to = Some(self.route);
        let body = match frame.size {
            Size::Large => {
                let head = Head::new(self.title, to)
                    .count(self.count)
                    .playing(playing)
                    .tool(play_button(&play, cx));
                let rows = rows(&self.group, frame, 0., |_, row| row, window, cx);
                inside()
                    .child(head.draw(frame, cx))
                    .child(rows)
                    .into_any_element()
            }
            Size::Wide => {
                let foot = self.foot.unwrap_or_else(|| self.count.into());
                Wide {
                    artwork,
                    open: to,
                    head: Head::new(self.title, to).playing(playing),
                    name: first.song.title.clone().into(),
                    to: None,
                    about: about(&first.song, cx).into_any_element(),
                    foot: Some(dim(foot, cx).into_any_element()),
                    corner: None,
                    tip: None,
                    play: Some(play),
                }
                .draw(frame, window, cx)
            }
            Size::Small => Small {
                artwork,
                open: to,
                name: self.title.into(),
                to,
                about: self.count.into(),
                lit: playing.is_some(),
                buttons: vec![play_button(&play, cx).into_any_element()],
            }
            .draw(frame, window, cx),
        };
        drawn(body, playing)
    }
}

fn daily(frame: &Frame, window: &mut Window, cx: &mut App) -> Drawn {
    let asked = frame.data.update(cx, |data, cx| data.daily(cx));
    let head = Head::new("每日推荐", Some(Route::Daily));
    let songs = match case(&asked, cx) {
        Case::Coming => return pending(Shape::Songs, frame),
        Case::Failed => return failed(head, again(asked), frame, cx),
        Case::There(songs) if songs.is_empty() => {
            let (icon, text) = (IconName::CalendarDays, "听几天歌，这里就有推荐了");
            return drawn(quiet(head, icon, text, None, frame, cx), None);
        }
        Case::There(songs) => songs,
    };
    let source = Source {
        origin: Origin::Daily,
        name: "每日推荐".into(),
        scene: Scene::Daily,
    };
    let foot = songs[0].reason.clone().map(Into::into);
    let all = songs.iter().map(|daily| Arc::new(daily.song.clone()));
    Set {
        title: "每日推荐",
        route: Route::Daily,
        count: format!("{} 首", songs.len()),
        group: Group::new(all, source),
        foot: foot.or(Some("".into())),
    }
    .draw(frame, window, cx)
}

fn tool(id: &'static str, icon: IconName, tip: &'static str, frame: &Frame) -> IconButton {
    let (side, sign) = match frame.size {
        Size::Large => (36., 17.),
        Size::Wide => (30., 17.),
        Size::Small => (28., 15.),
    };
    IconButton::new(id, icon)
        .size(px(side))
        .icon_size(px(sign))
        .tooltip(tip)
}

fn roam(frame: &Frame, window: &mut Window, cx: &mut App) -> Drawn {
    let to = Some(Route::Roam);
    let song = roaming::song(cx).and_then(|id| services(cx).songs.read(cx).song(id).cloned());
    let Some(song) = song else {
        if roaming::failure(cx).is_some() {
            let head = Head::new("私人漫游", to);
            return failed(head, Rc::new(roaming::prepare), frame, cx);
        }
        return pending(Shape::One, frame);
    };
    let playback = services(cx).playback.read(cx);
    let playing = roaming::is_on(playback).then(|| playback.is_playing());
    let waits = roaming::roam(playback).is_waiting();
    let is_on = playing.is_some();
    let id = song.id;
    let liked = services(cx).library.read(cx).is_liked(id);
    let accent = cx.theme().accent;
    let (heart, tip) = if liked {
        (IconName::HeartFilled, "取消喜欢")
    } else {
        (IconName::Heart, "喜欢")
    };
    let like = tool("tile-like", heart, tip, frame)
        .when(liked, |button| button.color(accent))
        .on_click(move |_, _, cx| song_actions::like(id, !liked, cx));
    let today = frame.today.clone();
    let no = DropdownMenu::new(
        "tile-dislike",
        tool("dislike-button", IconName::ThumbsDown, "不喜欢", frame).disabled(waits),
        move |_, cx| match today.update(cx, |today, cx| today.reasons(id, cx)) {
            Ok(reasons) => roaming::reasons_menu(&reasons, roaming::dislike, cx),
            Err(_) => lapis_ui::Menu::new(),
        },
    );
    let skip = tool("tile-skip", IconName::SkipForwardFilled, "跳过", frame)
        .disabled(waits)
        .on_click(|_, _, cx| services(cx).engine.player().next());
    // Until it roams there is only play; these keep their places.
    let when_on = |button: AnyElement| div().when(!is_on, |it| it.invisible()).child(button);
    let artwork = (song.album.artwork.clone(), song.album.id.0);
    let play = Play::Roam;
    let body = match frame.size {
        Size::Large => {
            let head = Head::new("私人漫游", to).playing(playing);
            let ratio = frame.w / frame.h;
            let is_low = ratio >= 1.2;
            let side = if is_low {
                (frame.h - 66.).min(frame.w - 172.)
            } else {
                (frame.h - 112.).min(frame.w - 76.)
            };
            let side = side.max(60.).floor();
            let (artwork, seed) = &artwork;
            let cover = artwork::cover(artwork, *seed, px(side), window, cx);
            let picture = div()
                .relative()
                .flex_none()
                .child(Cover::new(cover, px(side)).radius(cx.theme().radius_md))
                .child(over_button(&play, cx));
            let ground = cx.theme().ink(0.05);
            let tools = [
                when_on(like.into_any_element()),
                when_on(no.into_any_element()),
                when_on(skip.into_any_element()),
            ];
            let tools = tools.map(|button| button.rounded_full().bg(ground));
            let words = div()
                .min_w_0()
                .child(name(song.title.clone(), None, is_on, cx))
                .child(about(&song, cx));
            let head = head.draw(frame, cx);
            if is_low {
                let beside = div()
                    .flex_1()
                    .min_w_0()
                    .h(px(side))
                    .flex()
                    .flex_col()
                    .justify_end()
                    .child(words)
                    .child(
                        div()
                            .mt(px(14.))
                            .mb(px(22.))
                            .flex()
                            .gap(px(6.))
                            .children(tools),
                    );
                inside().child(head).child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .items_center()
                        .gap(px(16.))
                        .child(picture)
                        .child(beside),
                )
            } else {
                let is_high = ratio <= 0.6;
                let column = div().flex().flex_col().gap(px(6.)).children(tools);
                let upper = div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .when(!is_high, |upper| upper.flex_1().min_h_0())
                    .child(picture)
                    .child(column);
                let body = div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap(px(if is_high { 16. } else { 10. }))
                    .when(is_high, |body| body.justify_center().pb(px(28.)))
                    .child(upper)
                    .child(words);
                inside().child(head).child(body)
            }
            .into_any_element()
        }
        Size::Wide => {
            let foot = div()
                .ml(px(-7.))
                .flex()
                .gap(px(4.))
                .child(when_on(no.into_any_element()))
                .child(when_on(like.into_any_element()))
                .child(when_on(skip.into_any_element()));
            Wide {
                artwork,
                open: None,
                head: Head::new("私人漫游", to).playing(playing),
                name: song.title.clone().into(),
                to: None,
                about: about(&song, cx).into_any_element(),
                foot: Some(foot.into_any_element()),
                corner: None,
                tip: None,
                play: Some(play),
            }
            .draw(frame, window, cx)
        }
        Size::Small => Small {
            artwork,
            open: None,
            name: "私人漫游".into(),
            to,
            about: song.title.clone().into(),
            lit: is_on,
            buttons: vec![
                when_on(skip.into_any_element()).into_any_element(),
                play_button(&play, cx).into_any_element(),
            ],
        }
        .draw(frame, window, cx),
    };
    drawn(body, playing)
}

/// In the morning and late at night talk goes first.
fn resumed(period: Period, frame: &Frame, cx: &App) -> Option<Vec<Left>> {
    let mut all = going::all(frame.data.read(cx), cx)?;
    if period.is_quiet() {
        all.sort_by_key(|left| !left.is_talk());
    }
    Some(all)
}

fn resume(period: Period, frame: &Frame, window: &mut Window, cx: &mut App) -> Drawn {
    let to = Some(Route::Recent);
    let Some(all) = resumed(period, frame, cx) else {
        return pending(Shape::Rows, frame);
    };
    let Some(first) = all.first() else {
        let head = Head::new("继续听", to);
        let text = "没有放到一半的";
        return drawn(quiet(head, IconName::History, text, None, frame, cx), None);
    };
    let playing = all.iter().find_map(|left| left.playing(cx));
    if frame.size == Size::Small {
        let left = first.clone();
        let button = ring(
            0,
            first.part,
            32.,
            first.playing(cx),
            "接着听",
            move |cx| left.toggle(cx),
            cx,
        );
        let small = Small {
            artwork: first.artwork(),
            open: to,
            name: first.title(),
            to: None,
            about: format!("接着听 · {}", first.short()).into(),
            lit: false,
            buttons: vec![button],
        };
        return drawn(small.draw(frame, window, cx), playing);
    }
    let shown: Vec<Left> = all.into_iter().take(go_count(frame)).collect();
    let rows = shown.into_iter().enumerate().map(|(at, left)| {
        let is_away = frame.offline && !left.is_here(cx);
        let (artwork, seed) = left.artwork();
        let go = Go {
            cover: artwork::cover(&artwork, seed, go_cover(frame), window, cx),
            title: left.title(),
            note: if is_away {
                "没有下载".into()
            } else {
                left.note(cx).into()
            },
            part: left.part,
            playing: left.playing(cx),
            tip: "接着听",
            is_away,
            act: Rc::new(move |cx| left.toggle(cx)),
        };
        go.draw(at, frame, cx)
    });
    let rows: Vec<_> = rows.collect();
    let head = Head::new("继续听", to).playing(playing);
    let body = inside()
        .child(head.draw(frame, cx))
        .child(go_list(rows, frame));
    drawn(body, playing)
}

fn releases(frame: &Frame, window: &mut Window, cx: &mut App) -> Drawn {
    let kind = HomeKind::NewReleases;
    let asked = frame.data.update(cx, |data, cx| data.section(kind, cx));
    let head = |title: &'static str| Head::new(title, None);
    match case(&asked, cx) {
        Case::Coming => return pending(Shape::Songs, frame),
        Case::Failed => return failed(head("新专辑"), again(asked), frame, cx),
        Case::There(_) => {}
    }
    let albums = frame.data.read(cx).releases(cx).1;
    if albums.is_empty() {
        let (icon, text) = (IconName::Disc, "最近没有新专辑");
        return drawn(quiet(head("新专辑"), icon, text, None, frame, cx), None);
    }
    let count = albums.len();
    let at = frame.release % count;
    let summary = &albums[at];
    let whole = frame.data.update(cx, |data, cx| data.album(summary.id, cx));
    let whole = whole.read(cx).value().cloned();
    let day = whole.as_ref().and_then(|album| album.summary.released_at);
    let title = match day {
        Some(day) if days::of(day) == days::now().date() => "今天发行",
        _ => "新专辑",
    };
    let today = frame.today.clone();
    let slot = frame.slot;
    let theme = cx.theme();
    let pager = (count > 1).then(|| {
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(2.))
            .child(
                div()
                    .text_size(theme.text_caption)
                    .text_color(theme.text_tertiary)
                    .child(format!("{}/{count}", at + 1)),
            )
            .child(
                IconButton::new("next-release", IconName::ChevronRight)
                    .size(px(28.))
                    .icon_size(px(15.))
                    .tooltip("下一张")
                    .on_click(move |_, _, cx| {
                        let _ = today.update(cx, |today, cx| today.next_release(slot, cx));
                    }),
            )
    });
    let thing = Thing::from(summary);
    album(
        title,
        &thing,
        whole,
        &summary.artists,
        pager,
        frame,
        window,
        cx,
    )
}

#[allow(clippy::too_many_arguments)]
fn album(
    title: &'static str,
    thing: &Thing,
    whole: Option<Album>,
    artists: &[lapis_model::ArtistRef],
    pager: Option<Div>,
    frame: &Frame,
    window: &mut Window,
    cx: &mut App,
) -> Drawn {
    let route = thing.kind.route();
    let play = Play::Thing(thing.clone());
    let playing = play.playing(cx);
    let seed = match thing.kind {
        Kind::Album(id) => id.0,
        _ => 0,
    };
    let artwork = (thing.artwork.clone(), seed);
    let facts = whole.as_ref().map(|album| {
        let kind = album.summary.kind.as_ref();
        let kind = kind.map_or("专辑", words::album_kind);
        format!("{kind} · {} 首", album.songs.len())
    });
    let by = song_marks::artists(artists);
    let body = match frame.size {
        Size::Large => {
            let mut head = Head::new(title, None).playing(playing);
            if let Some(pager) = pager {
                head = head.tool(pager);
            }
            let cover = artwork::cover(&artwork.0, artwork.1, px(100.), window, cx);
            let picture = div()
                .id("tile-picture")
                .relative()
                .flex_none()
                .cursor_pointer()
                .on_click(move |_, _, cx| navigator::go(route, cx))
                .child(Cover::new(cover, px(100.)).radius(cx.theme().radius_md))
                .child(over_button(&play, cx));
            let words = div()
                .flex_1()
                .min_w_0()
                .child(name(
                    thing.title.clone(),
                    Some(route),
                    playing.is_some(),
                    cx,
                ))
                .child(sub(cx).truncate().child(by))
                .children(facts.map(|facts| dim(facts, cx).mt(px(1.))));
            let feature = div()
                .flex_none()
                .h(px(104.))
                .mb(px(8.))
                .flex()
                .items_center()
                .gap(px(14.))
                .child(picture)
                .child(words);
            let songs = match whole {
                Some(album) => {
                    let songs = album.songs.into_iter().map(Arc::new);
                    let group = Group::new(songs, thing.source());
                    rows(&group, frame, 112., |_, row| row, window, cx)
                }
                None => pending_rows(frame, 112.),
            };
            inside()
                .child(head.draw(frame, cx))
                .child(feature)
                .child(songs)
                .into_any_element()
        }
        Size::Wide => {
            let foot = div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(4.))
                .child(dim(facts.unwrap_or_default(), cx))
                .children(pager.map(|pager| pager.mr(px(-5.))));
            Wide {
                artwork,
                open: Some(route),
                head: Head::new(title, None).playing(playing),
                name: thing.title.clone().into(),
                to: Some(route),
                about: sub(cx).truncate().child(by).into_any_element(),
                foot: Some(foot.into_any_element()),
                corner: None,
                tip: None,
                play: Some(play),
            }
            .draw(frame, window, cx)
        }
        Size::Small => {
            let names: Vec<&str> = artists.iter().map(|artist| &*artist.name).collect();
            Small {
                artwork,
                open: Some(route),
                name: thing.title.clone().into(),
                to: Some(route),
                about: format!("{title} · {}", names.join("/")).into(),
                lit: playing.is_some(),
                buttons: vec![play_button(&play, cx).into_any_element()],
            }
            .draw(frame, window, cx)
        }
    };
    drawn(body, playing)
}

/// A list of which the first songs are known, and all of which plays.
fn songs_of(thing: &Thing, songs: Vec<Song>) -> Group {
    Group::new(songs.into_iter().map(Arc::new), thing.source())
}

fn plays_from(thing: &Thing, id: SongId, row: SongRow) -> SongRow {
    let thing = thing.clone();
    row.on_play(move |_, _, cx| {
        let playback = services(cx).playback.read(cx);
        if playback.track() == Some(Track::Song(id)) {
            playback.toggle(cx);
        } else {
            things::play_from(&thing, id, cx);
        }
    })
}

fn chart(id: PlaylistId, frame: &Frame, window: &mut Window, cx: &mut App) -> Drawn {
    let data = frame.data.read(cx);
    let title = playlist_title(id, data, cx).unwrap_or_else(|| "榜单".into());
    let groups = data.groups(cx);
    let mut charts = groups.iter().flat_map(|group| &group.charts);
    let known = charts.find(|chart| chart.id == id).cloned();
    let to = Some(Route::Chart(id));
    let thing = Thing {
        kind: Kind::Chart(id),
        title: title.clone(),
        artwork: known
            .as_ref()
            .map_or(Artwork::None, |it| it.artwork.clone()),
        summary: Summary::Unknown,
    };
    let top: Option<ChartEntry> = known.and_then(|chart| chart.top.first().cloned());
    // The list of charts tells of the first places of some of them only.
    let needs_all = frame.size == Size::Large || top.is_none();
    let asked = frame.data.update(cx, |data, cx| data.playlist(id, cx));
    let whole = match case(&asked, cx) {
        Case::There(whole) => Some(whole),
        Case::Failed if needs_all => {
            return failed(Head::new(title, to), again(asked), frame, cx);
        }
        Case::Coming if needs_all => return pending(Shape::Songs, frame),
        _ => None,
    };
    let play = Play::Thing(thing.clone());
    let playing = play.playing(cx);
    let first = whole
        .as_ref()
        .and_then(|whole| whole.songs.first().cloned());
    let Some(top) = top.or_else(|| {
        let song = first.clone()?;
        let names: Vec<&str> = song.artists.iter().map(|artist| &*artist.name).collect();
        Some(ChartEntry {
            song: song.id,
            title: song.title.clone(),
            artists: names.join("/").into(),
            artwork: song.album.artwork.clone(),
            rank: 1,
            last_rank: whole.as_ref()?.entries.first()?.last_rank,
        })
    }) else {
        let head = Head::new(title, to);
        let text = "这张榜还没有歌";
        return drawn(quiet(head, IconName::Trophy, text, None, frame, cx), None);
    };
    let artwork = (top.artwork.clone(), top.song.0);
    let body = match frame.size {
        Size::Large => {
            let whole = whole.expect("nothing is drawn without it");
            let ranks: Vec<LastRank> = whole.entries.iter().map(|it| it.last_rank).collect();
            let group = songs_of(&thing, whole.songs);
            let edit = |at: usize, row: SongRow| {
                let rank = at as u32 + 1;
                let last = ranks.get(at).copied().unwrap_or_default();
                let row = plays_from(&thing, group.picks[at].song.id, row);
                row.rank(rank).moved(moved(rank, last)).end("")
            };
            let head = Head::new(title, to)
                .playing(playing)
                .tool(play_button(&play, cx));
            let head = head.draw(frame, cx);
            let rows = rows(&group, frame, 0., edit, window, cx);
            inside().child(head).child(rows).into_any_element()
        }
        Size::Wide => {
            let story = match top.last_rank {
                LastRank::New => Some("刚上榜就是第一".to_owned()),
                LastRank::At(1) => Some("上一期也是第一".to_owned()),
                LastRank::At(last) => Some(format!("从第 {last} 升上来")),
                LastRank::Unknown => None,
            };
            let foot = story.map(|story| {
                let sign = match top.last_rank {
                    LastRank::At(1) => None,
                    last => moved(1, last).map(Moved),
                };
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .children(sign.map(|sign| div().ml(px(-6.)).child(sign)))
                    .child(dim(story, cx))
                    .into_any_element()
            });
            // Who was first before, and where that one is now.
            let tip = whole.as_ref().and_then(|whole| {
                let mut places = whole.entries.iter().zip(1_u32..);
                let (entry, rank) =
                    places.find(|(it, rank)| it.last_rank == LastRank::At(1) && *rank > 1)?;
                let song = services(cx).songs.read(cx).song(entry.song)?;
                Some(format!("原来的第一《{}》现在第 {rank}", song.title).into())
            });
            let by = match &first {
                Some(song) if song.id == top.song => about(song, cx),
                _ => sub(cx)
                    .truncate()
                    .child(SharedString::from(top.artists.clone())),
            };
            Wide {
                artwork,
                open: to,
                head: Head::new(title, to).playing(playing),
                name: top.title.clone().into(),
                to: None,
                about: by.into_any_element(),
                foot,
                corner: Some("第 1"),
                tip,
                play: Some(play),
            }
            .draw(frame, window, cx)
        }
        Size::Small => Small {
            artwork,
            open: to,
            name: top.title.clone().into(),
            to,
            about: format!("{title}第 1").into(),
            lit: playing.is_some(),
            buttons: vec![play_button(&play, cx).into_any_element()],
        }
        .draw(frame, window, cx),
    };
    drawn(body, playing)
}

fn playlist(id: PlaylistId, frame: &Frame, window: &mut Window, cx: &mut App) -> Drawn {
    let to = Some(Route::Playlist(id));
    let asked = frame.data.update(cx, |data, cx| data.playlist(id, cx));
    let title = playlist_title(id, frame.data.read(cx), cx);
    let head = |title: Option<Arc<str>>| {
        let title = title.unwrap_or_else(|| "歌单".into());
        Head::new(title, to)
    };
    let whole = match case(&asked, cx) {
        Case::There(whole) => whole,
        Case::Failed => return failed(head(title), again(asked), frame, cx),
        Case::Coming => return pending(Shape::Songs, frame),
    };
    let summary = &whole.summary;
    let thing = Thing {
        kind: Kind::Playlist(id),
        title: summary.title.clone(),
        artwork: summary.artwork.clone(),
        summary: Summary::Unknown,
    };
    let is_empty = whole.entries.is_empty();
    let count = format!("{} 首", thousands(whole.entries.len()));
    let play = (!is_empty).then(|| Play::Thing(thing.clone()));
    let playing = play.as_ref().and_then(|play| play.playing(cx));
    let artwork = (thing.artwork.clone(), id.0);
    let body = match frame.size {
        Size::Large => {
            if is_empty {
                let (icon, text) = (IconName::ListMusic, "歌单还是空的");
                let head = head(Some(thing.title.clone()));
                return drawn(quiet(head, icon, text, None, frame, cx), None);
            }
            let group = songs_of(&thing, whole.songs.clone());
            let edit = |at: usize, row: SongRow| plays_from(&thing, group.picks[at].song.id, row);
            let mut head = Head::new(thing.title.clone(), to)
                .count(count)
                .playing(playing);
            if let Some(play) = &play {
                head = head.tool(play_button(play, cx));
            }
            let head = head.draw(frame, cx);
            let rows = rows(&group, frame, 0., edit, window, cx);
            inside().child(head).child(rows).into_any_element()
        }
        Size::Wide => {
            let about = if is_empty {
                "还没有歌".into()
            } else {
                count
            };
            let foot = (!is_empty).then(|| {
                let ago = Calendar::now().ago(whole.updated_at);
                dim(format!("{ago}更新"), cx).into_any_element()
            });
            Wide {
                artwork,
                open: to,
                head: Head::new("歌单", None).playing(playing),
                name: thing.title.clone().into(),
                to,
                about: sub(cx).child(about).into_any_element(),
                foot,
                corner: None,
                tip: None,
                play,
            }
            .draw(frame, window, cx)
        }
        Size::Small => {
            let button = play.as_ref().map(|play| play_button(play, cx));
            Small {
                artwork,
                open: to,
                name: thing.title.clone().into(),
                to,
                about: if is_empty {
                    "还没有歌".into()
                } else {
                    count.into()
                },
                lit: playing.is_some(),
                buttons: button
                    .map(IntoElement::into_any_element)
                    .into_iter()
                    .collect(),
            }
            .draw(frame, window, cx)
        }
    };
    drawn(body, playing)
}

fn podcasts(frame: &Frame, window: &mut Window, cx: &mut App) -> Drawn {
    let to = Some(Route::Podcasts);
    if !account::is_signed_in(cx) {
        return suggested_podcasts(frame, window, cx);
    }
    let updates = frame.data.update(cx, |data, cx| data.updates(cx));
    let news: Vec<Arc<Episode>> = match case(&updates, cx) {
        Case::There(page) => page.items.into_iter().map(Arc::new).collect(),
        Case::Coming => return pending(Shape::Rows, frame),
        Case::Failed => {
            return failed(Head::new("播客更新", to), again(updates), frame, cx);
        }
    };
    if news.is_empty() {
        return suggested_podcasts(frame, window, cx);
    }
    let group = episodes::Group::new(news, episodes::mixed("播客更新"));
    let playing = (group.episodes.iter()).find_map(|it| listened::is_playing(it.id, cx));
    let toggle = |at: usize, group: &episodes::Group| -> Rc<dyn Fn(&mut App)> {
        let group = group.clone();
        Rc::new(move |cx| {
            if listened::is_playing(group.episodes[at].id, cx).is_some() {
                services(cx).playback.read(cx).toggle(cx);
            } else {
                group.play(at, cx);
            }
        })
    };
    if frame.size == Size::Small {
        let first = group.episodes[0].clone();
        let act = toggle(0, &group);
        let button = ring(
            0,
            0.,
            32.,
            listened::is_playing(first.id, cx),
            "播放",
            move |cx| act(cx),
            cx,
        );
        let small = Small {
            artwork: (first.artwork.clone(), first.podcast.id.0),
            open: Some(Route::Episode(first.id)),
            name: first.title.clone().into(),
            to: Some(Route::Episode(first.id)),
            about: format!("{} 新一期", first.podcast.title).into(),
            lit: false,
            buttons: vec![button],
        };
        return drawn(small.draw(frame, window, cx), playing);
    }
    let count = go_count(frame).min(group.episodes.len());
    let rows: Vec<_> = (0..count)
        .map(|at| {
            let episode = &group.episodes[at];
            let go = Go {
                cover: episodes::art(&episode.artwork, go_cover(frame), window, cx),
                title: episode.title.clone().into(),
                note: format!("{} · {}", episode.podcast.title, length(episode.duration)).into(),
                part: 0.,
                playing: listened::is_playing(episode.id, cx),
                tip: "播放",
                is_away: false,
                act: toggle(at, &group),
            };
            go.draw(at, frame, cx)
        })
        .collect();
    let head = Head::new("播客更新", to).playing(playing);
    let body = inside()
        .child(head.draw(frame, cx))
        .child(go_list(rows, frame));
    drawn(body, playing)
}

/// For who subscribed to none.
fn suggested_podcasts(frame: &Frame, window: &mut Window, cx: &mut App) -> Drawn {
    let to = Some(Route::Podcasts);
    let kind = HomeKind::Podcasts;
    let asked = frame.data.update(cx, |data, cx| data.section(kind, cx));
    match case(&asked, cx) {
        Case::Coming => return pending(Shape::Rows, frame),
        Case::Failed => return failed(Head::new("播客", to), again(asked), frame, cx),
        Case::There(_) => {}
    }
    let all = frame.data.read(cx).podcasts(cx);
    let Some(first) = all.first() else {
        let head = Head::new("播客", to);
        let text = "订阅的播客有了新一期，会在这里";
        return drawn(quiet(head, IconName::Podcast, text, None, frame, cx), None);
    };
    let playing = |thing: &Thing, cx: &App| thing.kind.playing(cx);
    let any = all.iter().find_map(|it| playing(&Thing::from(it), cx));
    if frame.size == Size::Small {
        let thing = Thing::from(first);
        let now = playing(&thing, cx);
        let (artwork, title) = (thing.artwork.clone(), thing.title.clone());
        let route = thing.kind.route();
        let button = ring(
            0,
            0.,
            32.,
            now,
            "播放",
            move |cx| things::play(&thing, cx),
            cx,
        );
        let small = Small {
            artwork: (artwork, first.id.0),
            open: Some(route),
            name: title.into(),
            to: Some(route),
            about: first.description.clone().unwrap_or_default().into(),
            lit: false,
            buttons: vec![button],
        };
        return drawn(small.draw(frame, window, cx), any);
    }
    let rows: Vec<_> = (all.iter().take(go_count(frame)).enumerate())
        .map(|(at, podcast)| {
            let thing = Thing::from(podcast);
            let go = Go {
                cover: episodes::art(&podcast.artwork, go_cover(frame), window, cx),
                title: podcast.title.clone().into(),
                note: podcast.description.clone().unwrap_or_default().into(),
                part: 0.,
                playing: playing(&thing, cx),
                tip: "播放",
                is_away: false,
                act: Rc::new(move |cx| things::play(&thing, cx)),
            };
            go.draw(at, frame, cx)
        })
        .collect();
    let head = Head::new("播客", to).playing(any);
    let body = inside()
        .child(head.draw(frame, cx))
        .child(go_list(rows, frame));
    drawn(body, any)
}

const WEEKDAYS: [&str; 7] = ["一", "二", "三", "四", "五", "六", "日"];

fn week(frame: &Frame, window: &mut Window, cx: &mut App) -> Drawn {
    let head = Head::new("近 7 天", Some(Route::Recent));
    let data = frame.data.read(cx);
    let Some(past) = &data.past else {
        return pending(Shape::Rows, frame);
    };
    let (before, now) = past.days.split_at(DAYS - 7);
    let (sum, sum_before): (Duration, Duration) = (now.iter().sum(), before.iter().sum());
    if sum < Duration::from_secs(60) {
        let text = "这几天还没听歌";
        return drawn(quiet(head, IconName::Chart, text, None, frame, cx), None);
    }
    let most = now.iter().max().copied().unwrap_or_default();
    let (now, top): (Vec<Duration>, Vec<_>) = (now.to_vec(), past.top.clone());
    let theme = cx.theme();
    let minutes = sum.as_secs() / 60;
    let number = |number: u64| {
        div()
            .text_size(px(22.))
            .line_height(relative(1.15))
            .font_weight(FontWeight::BOLD)
            .text_color(theme.text)
            .child(number.to_string())
    };
    let total = div()
        .flex()
        .items_end()
        .gap(px(3.))
        .whitespace_nowrap()
        .text_size(theme.text_small)
        .text_color(theme.text_secondary)
        .when(minutes >= 60, |total| {
            total.child(number(minutes / 60)).child("小时")
        })
        .when(minutes % 60 > 0 || minutes < 60, |total| {
            total.child(number(minutes % 60)).child("分")
        });
    let change = {
        let (more, by) = if sum >= sum_before {
            ("多", sum - sum_before)
        } else {
            ("少", sum_before - sum)
        };
        if by < Duration::from_secs(60) {
            "和前 7 天一样多".to_owned()
        } else {
            format!("比前 7 天{more} {}", length(by))
        }
    };
    let today = days::now().date().weekday().to_monday_zero_offset() as usize;
    let is_small = frame.size == Size::Small;
    // What is left for them beside the words.
    let room = match frame.size {
        Size::Small => frame.h - 94.,
        Size::Wide => frame.h - 70.,
        Size::Large => 40.,
    };
    let bars = now.iter().enumerate().map(|(at, time)| {
        let is_today = at == 6;
        let day = WEEKDAYS[(today + 1 + at) % 7];
        let tip = if is_today {
            format!("今天 {}", length(*time))
        } else {
            format!("周{day} {}", length(*time))
        };
        let part = time.as_secs_f32() / most.as_secs_f32().max(1.);
        let (ink, over) = if is_today {
            (theme.ink(0.62), theme.ink(0.62))
        } else {
            (theme.ink(0.16), theme.ink(0.3))
        };
        let bar = div()
            .w_full()
            .max_w(px(26.))
            .h(px((room * part).max(3.)))
            .rounded(px(3.))
            .bg(ink)
            .group_hover("bar", move |style| style.bg(over));
        let label = (!is_small).then(|| {
            div()
                .flex_none()
                .text_size(px(10.))
                .line_height(relative(1.2))
                .text_color(theme.text_tertiary)
                .child(if is_today { "今" } else { day })
        });
        let column = div()
            .group("bar")
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.))
            .child(
                div()
                    .h(px(room))
                    .w_full()
                    .flex()
                    .items_end()
                    .justify_center()
                    .child(bar),
            )
            .children(label);
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(tipped(("bar", at), tip, column))
    });
    let bars = div()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .flex()
        .gap(px(if is_small { 5. } else { 6. }))
        .children(bars.collect::<Vec<_>>());
    let body = match frame.size {
        Size::Small => inside()
            .child(head.draw(frame, cx))
            .child(total)
            .child(bars.mt(px(8.))),
        Size::Wide => inside().child(head.draw(frame, cx)).child(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .items_center()
                .gap(px(18.))
                .child(
                    div()
                        .flex_none()
                        .child(total)
                        .child(sub(cx).whitespace_nowrap().child(change)),
                )
                .child(div().flex_1().min_w_0().h_full().flex().child(bars)),
        ),
        Size::Large => {
            let songs = top.iter().filter_map(|it| {
                let song = services(cx).songs.read(cx).song(it.song)?.clone();
                Some((song, it.times))
            });
            let (songs, times): (Vec<Arc<Song>>, Vec<u32>) = songs.unzip();
            let source = Source {
                origin: Origin::Other,
                name: "近 7 天听得最多".into(),
                scene: Scene::Elsewhere,
            };
            let upper = div()
                .flex_none()
                .h(px(104.))
                .mb(px(8.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(div().child(total).child(sub(cx).child(change)))
                .child(bars);
            let group = Group::new(songs, source);
            let playing = group.playing(cx);
            let head = head.playing(playing).draw(frame, cx);
            let edit = |at: usize, row: SongRow| row.end(format!("{} 次", times[at]));
            let rows =
                (!group.picks.is_empty()).then(|| rows(&group, frame, 112., edit, window, cx));
            let body = inside().child(head).child(upper).children(rows);
            return drawn(body, playing);
        }
    };
    drawn(body, None)
}

fn local(frame: &Frame, window: &mut Window, cx: &mut App) -> Drawn {
    let state = services(cx).engine.local().state();
    let files = state.songs.all();
    if files.is_empty() {
        let head = Head::new("本地音乐", Some(Route::Local));
        let text = "还没有添加文件夹";
        return drawn(
            quiet(head, IconName::HardDrive, text, None, frame, cx),
            None,
        );
    }
    let source = Source {
        origin: Origin::Local,
        name: "本地音乐".into(),
        scene: Scene::Elsewhere,
    };
    Set {
        title: "本地音乐",
        route: Route::Local,
        count: format!("{} 首", thousands(files.len())),
        group: Group::of_files(files, source),
        foot: None,
    }
    .draw(frame, window, cx)
}

fn downloads(frame: &Frame, window: &mut Window, cx: &mut App) -> Drawn {
    let songs = item::downloaded(cx);
    if songs.is_empty() {
        let head = Head::new("下载好的歌", Some(Route::Downloads));
        let text = "还没有下载好的歌";
        return drawn(quiet(head, IconName::Download, text, None, frame, cx), None);
    }
    Set {
        title: "下载好的歌",
        route: Route::Downloads,
        count: format!("{} 首", thousands(songs.len())),
        group: Group::new(songs, item::downloads_source()),
        foot: None,
    }
    .draw(frame, window, cx)
}

fn kept(id: AlbumId, frame: &Frame, window: &mut Window, cx: &mut App) -> Drawn {
    let songs = item::downloaded(cx).into_iter();
    let songs: Vec<_> = songs.filter(|song| song.album.id == id).collect();
    let Some(first) = songs.first() else {
        return downloads(frame, window, cx);
    };
    let (title, artwork) = (first.album.name.clone(), first.album.artwork.clone());
    let artists = first.artists.clone();
    // Only what is here plays from it.
    let source = Source {
        origin: Origin::Album(id),
        name: title.clone(),
        scene: Scene::Elsewhere,
    };
    let to = Some(Route::Album(id));
    let count = format!("已下载 · {} 首", songs.len());
    let group = Group::new(songs, source);
    let play = Play::Group(group.clone());
    let playing = play.playing(cx);
    let artwork = (artwork, id.0);
    let body = match frame.size {
        Size::Large => {
            let head = Head::new(title, to)
                .count(count)
                .playing(playing)
                .tool(play_button(&play, cx));
            let head = head.draw(frame, cx);
            let rows = rows(&group, frame, 0., |_, row| row, window, cx);
            inside().child(head).child(rows).into_any_element()
        }
        Size::Wide => Wide {
            artwork,
            open: to,
            head: Head::new("专辑", None).playing(playing),
            name: title.into(),
            to,
            about: sub(cx)
                .truncate()
                .child(song_marks::artists(&artists))
                .into_any_element(),
            foot: Some(dim(count, cx).into_any_element()),
            corner: None,
            tip: None,
            play: Some(play),
        }
        .draw(frame, window, cx),
        Size::Small => Small {
            artwork,
            open: to,
            name: title.into(),
            to,
            about: count.into(),
            lit: playing.is_some(),
            buttons: vec![play_button(&play, cx).into_any_element()],
        }
        .draw(frame, window, cx),
    };
    drawn(body, playing)
}

fn sign_in(cx: &App) -> Drawn {
    let words = "每日推荐、私人漫游、没放完的专辑和播客";
    let body = inside()
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .line_height(relative(1.4))
                .child("登录后，这里会变成你的"),
        )
        .child(sub(cx).mt(px(4.)).child(words))
        .child(div().flex_1())
        .child(
            div().flex().child(
                Button::new("home-login", "登录")
                    .small()
                    .variant(ButtonVariant::Secondary)
                    .on_click(|_, _, cx| login::open(cx)),
            ),
        );
    drawn(body, None)
}
