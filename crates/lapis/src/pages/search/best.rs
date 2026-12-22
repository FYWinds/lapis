//! The one thing the words most likely mean, large.

use std::sync::Arc;

use gpui::{
    App, FontWeight, IntoElement, Pixels, SharedString, Window, div, prelude::*, px, relative,
};
use lapis_model::BestMatch;
use lapis_ui::format::{Calendar, count, thousands};
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, ContextMenu, Cover, IconName, Skeleton, metrics,
};

use crate::shell::account::{self, Act};
use crate::shell::navigator;
use crate::text;
use crate::things::cards;
use crate::things::song_marks::names;
use crate::things::{self, Thing};
use crate::words;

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
                count => text::search::albums_of_artist(thousands(count as usize)),
            };
            (text::common::artist().into(), details)
        }
        BestMatch::Album(album) => {
            let year = album.released_at.map(|at| Calendar::now().day(at).year());
            let parts = [
                Some(names(&album.artists).to_string()),
                year.map(|year| year.to_string()),
            ];
            (
                words::album_kind(album.kind.as_ref()).to_owned().into(),
                join(parts),
            )
        }
        BestMatch::Playlist(playlist) => {
            let owner = playlist.owner.as_ref().map(|owner| owner.name.to_string());
            let songs = playlist
                .song_count
                .map(|count| text::common::songs(thousands(count as usize)));
            let plays = text::common::plays(count(playlist.play_count));
            let details = join([owner, songs, Some(plays)]);
            (text::common::playlist().into(), details)
        }
        BestMatch::Podcast(podcast) => {
            let details = text::common::episodes(thousands(podcast.episode_count as usize));
            (text::common::podcast().into(), details)
        }
    }
}

fn join<const COUNT: usize>(parts: [Option<String>; COUNT]) -> String {
    let parts: Vec<String> = parts.into_iter().flatten().collect();
    parts.join(" · ")
}

/// Takes it into the collection, or out of it. Not for what is the account's
/// own.
fn keep(thing: &Thing, cx: &App) -> Option<Button> {
    let is_kept = things::is_kept(thing, cx)?;
    let (act, label) = things::keep_words(thing, is_kept);
    let (label, icon) = match (is_kept, act) {
        (false, _) => (label, IconName::Plus),
        (true, Act::Follow) => (text::search::followed(), IconName::Check),
        (true, Act::Subscribe) => (text::search::subscribed(), IconName::Check),
        (true, _) => (text::common::saved(), IconName::Check),
    };
    let thing = thing.clone();
    let button = Button::new("best-keep", label)
        .icon(icon)
        .locked(account::locked(act, cx))
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            things::keep(&thing, !is_kept, cx);
        });
    Some(button)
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
        (true, _) => (text::common::pause(), IconName::PauseFilled),
        (false, true) => (text::search::play_popular(), IconName::PlayFilled),
        (false, false) => (text::common::play(), IconName::PlayFilled),
    };
    let keep = keep(&thing, cx);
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
    let bar = |width: f32, height: f32| Skeleton::bar(px(width), px(height));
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
