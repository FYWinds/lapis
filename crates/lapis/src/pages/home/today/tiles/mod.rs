//! The content of the tiles. Every kind can be drawn in all three sizes, so any
//! two tiles can swap places and still fill their slots.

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
use crate::text::{common, home_today as text};

use self::parts::{Head, Shape, failed, inside, pending, quiet, sub};

/// The hover group for controls that are only visible under the pointer.
pub const GROUP: &str = "tile";

/// What a slot shows: the tile the user chose, or a replacement when that one
/// needs an account or the network.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tile {
    Own(HomeTile),
    SignIn,
    Downloads,
    /// An album with at least one downloaded song.
    Kept(AlbumId),
}

type Text = fn() -> &'static str;

/// The kinds the user can choose from, each with its icon, name and description.
pub const KINDS: [(HomeTile, IconName, Text, Text); 11] = [
    (
        HomeTile::Daily,
        IconName::CalendarDays,
        common::daily,
        text::daily_hint,
    ),
    (
        HomeTile::PastDaily,
        IconName::History,
        common::past_daily,
        text::past_daily_hint,
    ),
    (
        HomeTile::StyleDaily,
        IconName::Palette,
        common::style_daily,
        text::style_daily_hint,
    ),
    (
        HomeTile::Roam,
        IconName::Radio,
        common::roaming,
        text::roaming_hint,
    ),
    (
        HomeTile::Resume,
        IconName::History,
        text::resume,
        text::resume_hint,
    ),
    (
        HomeTile::TopChart,
        IconName::Trophy,
        text::top_chart,
        text::top_chart_hint,
    ),
    (
        HomeTile::NewReleases,
        IconName::Disc,
        text::new_today,
        text::new_today_hint,
    ),
    (HomeTile::Week, IconName::Chart, text::week, text::week_hint),
    (
        HomeTile::Podcasts,
        IconName::Podcast,
        text::podcast_updates,
        text::podcast_updates_hint,
    ),
    (
        HomeTile::Playlist(PlaylistId(0)),
        IconName::ListMusic,
        text::one_playlist,
        text::one_playlist_hint,
    ),
    (
        HomeTile::Local,
        IconName::HardDrive,
        common::local_music,
        text::local_hint,
    ),
];

/// The icon and name of a tile, for places that do not draw the tile itself.
pub fn sign(tile: Tile, data: &HomeData, cx: &App) -> (IconName, SharedString) {
    let named = |title: Option<Arc<str>>, other: &'static str| match title {
        Some(title) => title.into(),
        None => SharedString::from(other),
    };
    match tile {
        Tile::Own(HomeTile::Playlist(id)) => {
            let title = playlist_title(id, data, cx);
            (IconName::ListMusic, named(title, common::playlist()))
        }
        Tile::Own(HomeTile::Chart(id)) => {
            let title = playlist_title(id, data, cx);
            (IconName::Trophy, named(title, common::chart()))
        }
        Tile::Own(tile) => {
            let kind = KINDS.iter().find(|kind| kind.0 == tile);
            kind.map_or((IconName::Disc, "".into()), |kind| {
                (kind.1, (kind.2)().into())
            })
        }
        Tile::SignIn => (IconName::CircleUser, common::sign_in().into()),
        Tile::Downloads => (IconName::Download, common::downloads().into()),
        Tile::Kept(_) => (IconName::Disc, common::album().into()),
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

/// The page a tile opens, and what can be pinned from its menu.
pub fn leads(tile: Tile, data: &HomeData, cx: &App) -> (Option<Route>, Option<lapis_store::Pin>) {
    use lapis_store::Pin;
    match tile {
        Tile::Own(HomeTile::Daily) => (Some(Route::Daily), Some(Pin::Daily)),
        Tile::Own(HomeTile::PastDaily) => (Some(Route::PastDaily), Some(Pin::PastDaily)),
        Tile::Own(HomeTile::StyleDaily) => (Some(Route::StyleDaily), Some(Pin::StyleDaily)),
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

/// The slot a tile is drawn in.
pub struct Frame {
    pub size: Size,
    pub w: f32,
    pub h: f32,
    pub slot: usize,
    pub data: Entity<HomeData>,
    pub today: WeakEntity<Today>,
    pub offline: bool,
    /// Which new album to show, modulo the number of albums.
    pub release: usize,
}

/// The content of a tile, and its playback state if it is the current source.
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
        Tile::Own(HomeTile::PastDaily) => songs::past_daily(frame, window, cx),
        Tile::Own(HomeTile::StyleDaily) => songs::style_daily(frame, window, cx),
        Tile::Own(HomeTile::Roam) => roam::roam(frame, window, cx),
        Tile::Own(HomeTile::Resume) => going::resume(period, frame, window, cx),
        Tile::Own(HomeTile::NewReleases) => songs::releases(frame, window, cx),
        Tile::Own(HomeTile::TopChart) => {
            let charts = frame.data.update(cx, |data, cx| data.charts(cx));
            let head = Head::new(text::top_chart(), Some(Route::Charts));
            match Stand::of(&charts, cx) {
                Stand::Coming => pending(Shape::Songs, frame),
                Stand::Failed(retry) => failed(head, retry, frame, cx),
                Stand::There(..) => match top_chart(frame.data.read(cx), cx) {
                    Some(id) => songs::chart(id, frame, window, cx),
                    None => {
                        let text = text::top_chart_none();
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
    let body = inside()
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .line_height(relative(1.4))
                .child(text::signed_out()),
        )
        .child(sub(cx).mt(px(4.)).child(text::signed_out_hint()))
        .child(div().flex_1())
        .child(
            div().flex().child(
                Button::new("home-login", common::sign_in())
                    .small()
                    .variant(ButtonVariant::Secondary)
                    .on_click(|_, _, cx| login::open(cx)),
            ),
        );
    drawn(body, None)
}
