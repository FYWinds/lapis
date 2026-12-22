//! The one thing the words most likely mean, large.

use std::sync::Arc;

use gpui::{
    App, FontWeight, IntoElement, Pixels, SharedString, Window, div, prelude::*, px, relative,
};
use lapis_model::{BestMatch, PlaylistSummary};
use lapis_ui::format::{Calendar, count, thousands};
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, ContextMenu, Cover, IconName, Skeleton, metrics,
};

use crate::account::{self, Act};
use crate::pages::album;
use crate::services::services;
use crate::things::{self, Thing};
use crate::{cards, collection, dialogs, navigator};

/// Beside the songs it is this wide.
pub const WIDTH: f32 = 320.;
/// Above them it is this high.
const HEIGHT: f32 = 152.;
const COVER: f32 = 116.;
const PADDING: f32 = 18.;

pub fn thing(best: &BestMatch) -> Thing {
    match best {
        BestMatch::Artist(artist) => Thing::from(artist),
        BestMatch::Album(album) => Thing::from(album),
        BestMatch::Playlist(playlist) => Thing::from(playlist),
        BestMatch::Podcast(podcast) => Thing::from(podcast),
    }
}

/// What it is, and what else to know.
fn describe(best: &BestMatch) -> (SharedString, String) {
    match best {
        BestMatch::Artist(artist) => {
            let details = match artist.album_count {
                0 => String::new(),
                count => format!("{} 张专辑", thousands(count as usize)),
            };
            ("歌手".into(), details)
        }
        BestMatch::Album(album) => {
            let names: Vec<&str> = album.artists.iter().map(|it| &*it.name).collect();
            let year = album.released_at.map(|at| Calendar::now().day(at).year());
            let parts = [Some(names.join(" / ")), year.map(|year| year.to_string())];
            (album::kind(album.kind.as_ref()), join(parts))
        }
        BestMatch::Playlist(playlist) => {
            let owner = playlist.owner.as_ref().map(|owner| owner.name.to_string());
            let songs = playlist
                .song_count
                .map(|count| format!("{} 首", thousands(count as usize)));
            let plays = format!("播放 {} 次", count(playlist.play_count));
            ("歌单".into(), join([owner, songs, Some(plays)]))
        }
        BestMatch::Podcast(podcast) => {
            let details = format!("{} 期", thousands(podcast.episode_count as usize));
            ("播客".into(), details)
        }
    }
}

fn join<const COUNT: usize>(parts: [Option<String>; COUNT]) -> String {
    let parts: Vec<String> = parts.into_iter().flatten().collect();
    parts.join(" · ")
}

/// Takes it into the collection, or out of it. Not for what is the account's
/// own.
fn keep(best: &BestMatch, cx: &App) -> Option<Button> {
    let button = |is_kept: bool, [no, yes]: [&'static str; 2], act: Act| {
        let (label, icon) = if is_kept {
            (yes, IconName::Check)
        } else {
            (no, IconName::Plus)
        };
        Button::new("best-keep", label)
            .icon(icon)
            .locked(account::locked(act, cx))
    };
    let collection = services(cx).collection.read(cx);
    Some(match best {
        BestMatch::Artist(artist) => {
            let is_kept = account::is_signed_in(cx) && is_in(collection, artist);
            let artist = artist.clone();
            button(is_kept, ["关注", "已关注"], Act::Follow).on_click(move |_, _, cx| {
                cx.stop_propagation();
                collection::keep(artist.clone(), !is_kept, cx);
            })
        }
        BestMatch::Album(album) => {
            let is_kept = account::is_signed_in(cx) && is_in(collection, album);
            let album = album.clone();
            button(is_kept, ["收藏", "已收藏"], Act::Keep).on_click(move |_, _, cx| {
                cx.stop_propagation();
                collection::keep(album.clone(), !is_kept, cx);
            })
        }
        BestMatch::Podcast(podcast) => {
            let is_kept = account::is_signed_in(cx) && is_in(collection, podcast);
            let podcast = podcast.clone();
            button(is_kept, ["订阅", "已订阅"], Act::Subscribe).on_click(move |_, _, cx| {
                cx.stop_propagation();
                collection::keep(podcast.clone(), !is_kept, cx);
            })
        }
        BestMatch::Playlist(playlist) => {
            let is_kept = is_subscribed(playlist, cx)?;
            let playlist = playlist.clone();
            button(is_kept, ["收藏", "已收藏"], Act::Keep).on_click(move |_, _, cx| {
                cx.stop_propagation();
                dialogs::subscribe(playlist.clone(), !is_kept, cx);
            })
        }
    })
}

fn is_in<T: collection::Collected>(collection: &collection::Collection, item: &T) -> bool {
    collection.shelf::<T>().has(item.id()).unwrap_or(false)
}

/// `None` for the account's own.
fn is_subscribed(playlist: &PlaylistSummary, cx: &App) -> Option<bool> {
    let library = services(cx).library.read(cx);
    let me = library.user().map(|me| me.user.id);
    if me.is_some() && playlist.owner.as_ref().map(|owner| owner.id) == me {
        return None;
    }
    let mine = library.playlists().value().into_iter().flatten();
    Some(mine.into_iter().any(|it| it.id == playlist.id))
}

/// `beside` the songs, as high as they are, or above them.
pub fn card(
    best: &BestMatch,
    beside: bool,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let thing = thing(best);
    let kind = thing.kind;
    let art = cards::art(&thing, px(COVER), window, cx);
    let (what, details) = describe(best);
    let is_artist = matches!(best, BestMatch::Artist(_));
    let is_playing = kind.playing(cx) == Some(true);
    let (label, icon) = match (is_playing, is_artist) {
        (true, _) => ("暂停", IconName::PauseFilled),
        (false, true) => ("播放热门", IconName::PlayFilled),
        (false, false) => ("播放", IconName::PlayFilled),
    };
    let keep = keep(best, cx);
    let played = thing.clone();
    let play = Button::new("best-play", label)
        .icon(icon)
        .variant(ButtonVariant::Primary)
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            things::play(&played, cx);
        });
    let theme = cx.theme();
    let radius: Pixels = if is_artist {
        px(COVER / 2.)
    } else {
        theme.radius_lg
    };
    let title: Arc<str> = thing.title.clone();
    let words = div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .child(what),
        )
        .child(
            div()
                .text_size(px(21.))
                .font_weight(FontWeight::BOLD)
                .line_height(relative(1.3))
                .text_ellipsis()
                .line_clamp(2)
                .child(SharedString::from(title)),
        )
        .child(
            div()
                .truncate()
                .text_size(theme.text_small)
                .text_color(theme.text_secondary)
                .child(details),
        );
    let buttons = div()
        .flex()
        .gap(px(8.))
        .mt(px(12.))
        .child(play)
        .children(keep);
    let cover = Cover::new(art, px(COVER)).radius(radius);
    let hover = theme.ink(0.07);
    let card = frame(beside)
        .id("best")
        .rounded(theme.radius_lg)
        .bg(theme.ink(0.04))
        .hover(move |style| style.bg(hover))
        .cursor_pointer()
        .on_click(move |_, _, cx| navigator::go(kind.route(), cx))
        .child(div().flex_none().child(cover));
    let card = if beside {
        card.child(words.mt(px(12.)))
            .child(div().flex_1())
            .child(buttons)
    } else {
        card.child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .justify_end()
                .child(words)
                .child(buttons),
        )
    };
    let card = ContextMenu::new("best-menu", card, move |_, cx| things::menu(&thing, cx));
    outer(beside).child(card)
}

fn outer(beside: bool) -> gpui::Div {
    div()
        .flex_1()
        .flex()
        .flex_col()
        .ml(px(metrics::GUTTER))
        .when(!beside, |outer| outer.mr(px(metrics::GUTTER)))
}

fn frame(beside: bool) -> gpui::Div {
    let card = div().p(px(PADDING)).flex();
    if beside {
        card.flex_1().flex_col()
    } else {
        card.h(px(HEIGHT)).gap(px(20.))
    }
}

/// The same while nothing is known.
pub fn pending(beside: bool, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let bar = |width: f32, height: f32| Skeleton::new().w(px(width)).h(px(height)).rounded_full();
    let button = |width: f32| Skeleton::new().w(px(width)).h(px(32.)).rounded(px(8.));
    let words = div()
        .flex()
        .flex_col()
        .gap(px(9.))
        .child(bar(32., 9.))
        .child(bar(140., 17.))
        .child(bar(110., 9.));
    let buttons = div()
        .mt(px(14.))
        .flex()
        .gap(px(8.))
        .child(button(102.))
        .child(button(80.));
    let card = frame(beside)
        .rounded(theme.radius_lg)
        .bg(theme.ink(0.04))
        .child(Skeleton::new().flex_none().size(px(COVER)).rounded_full());
    let card = if beside {
        card.child(words.mt(px(14.)))
            .child(div().flex_1())
            .child(buttons)
    } else {
        let side = div().flex().flex_col().justify_end();
        card.child(side.child(words).child(buttons))
    };
    outer(beside).child(card)
}
