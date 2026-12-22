//! What stands in the tiles. Every kind can be drawn at all three sizes, so
//! wherever two of them trade places all tiles are full.

mod going;
mod parts;
mod roam;
mod songs;
mod week;

use std::sync::Arc;

use gpui::{
    AnyElement, App, Entity, FontWeight, IntoElement, SharedString, WeakEntity, Window, div,
    prelude::*, px, relative,
};
use lapis_model::{AlbumId, PlaylistId};
use lapis_store::HomeTile;
use lapis_ui::{Button, ButtonVariant, IconName};

use super::places::Size;
use super::{Period, Today};
use crate::login;
use crate::pages::home::data::HomeData;
use crate::pages::part::Stand;
use crate::services::services;
use crate::shell::route::Route;

use self::parts::{Head, Shape, failed, inside, pending, quiet, sub};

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
    if let Some(chart) = data.all_charts(cx).find(|chart| chart.id == id) {
        return Some(chart.title.clone());
    }
    let card = data.cards(cx).iter().find(|card| card.id == id);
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
    data.ordered_charts(cx).first().map(|chart| chart.id)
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

pub fn draw(tile: Tile, period: Period, frame: &Frame, window: &mut Window, cx: &mut App) -> Drawn {
    match tile {
        Tile::Own(HomeTile::Daily) => songs::daily(frame, window, cx),
        Tile::Own(HomeTile::Roam) => roam::roam(frame, window, cx),
        Tile::Own(HomeTile::Resume) => going::resume(period, frame, window, cx),
        Tile::Own(HomeTile::NewReleases) => songs::releases(frame, window, cx),
        Tile::Own(HomeTile::TopChart) => {
            let charts = frame.data.update(cx, |data, cx| data.charts(cx));
            let head = Head::new("榜单第一名", Some(Route::Charts));
            match Stand::of(&charts, cx) {
                Stand::Coming => pending(Shape::Songs, frame),
                Stand::Failed(retry) => failed(head, retry, frame, cx),
                Stand::There(..) => match top_chart(frame.data.read(cx), cx) {
                    Some(id) => songs::chart(id, frame, window, cx),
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
            songs::chart(id, frame, window, cx)
        }
        Tile::Own(HomeTile::Playlist(id)) => songs::playlist(id, frame, window, cx),
        Tile::Own(HomeTile::Podcasts) => going::podcasts(frame, window, cx),
        Tile::Own(HomeTile::Week) => week::week(frame, window, cx),
        Tile::Own(HomeTile::Local) => songs::local(frame, window, cx),
        Tile::Downloads => songs::downloads(frame, window, cx),
        Tile::Kept(id) => songs::kept(id, frame, window, cx),
        Tile::SignIn => sign_in(cx),
    }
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
