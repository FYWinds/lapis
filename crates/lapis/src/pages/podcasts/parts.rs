//! What the pages about podcasts have in common.

use std::rc::Rc;

use gpui::{App, AppContext as _, Context, Entity, Pixels, Window, div, prelude::*, px};
use lapis_model::{Episode, PodcastCategory, PodcastFee, PodcastSummary, Thread};
use lapis_store::CacheKey;
use lapis_ui::{Button, Card, CardShape, EpisodeRow, IconName, LinkText, metrics};

use crate::account::{self, Act};
use crate::asked::Asked;
use crate::cards;
use crate::collection;
use crate::comments::Comments;
use crate::episodes;
use crate::navigator;
use crate::route::Route;
use crate::services::services;
use crate::things::{self, Thing};

/// No line of a comment is wider.
const READ: f32 = 760.;

pub fn categories(cx: &mut Context<Asked<Vec<PodcastCategory>>>) -> Asked<Vec<PodcastCategory>> {
    let key = || CacheKey::other("podcast_categories");
    Asked::new(key, |service| service.podcast_categories(), cx)
}

pub fn top_podcasts(cx: &mut Context<Asked<Vec<PodcastSummary>>>) -> Asked<Vec<PodcastSummary>> {
    let key = || CacheKey::other("top_podcasts");
    Asked::new(key, |service| service.top_podcasts(), cx)
}

pub fn top_episodes(cx: &mut Context<Asked<Vec<Episode>>>) -> Asked<Vec<Episode>> {
    let key = || CacheKey::other("top_episodes");
    Asked::new(key, |service| service.top_episodes(), cx)
}

/// A card that says what a podcast is about. `fresh` is how many episodes came
/// out since the user last looked.
pub fn card(
    podcast: &PodcastSummary,
    fresh: u32,
    width: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> Card {
    let card = cards::podcast(podcast, None, fresh, CardShape::Square, width, window, cx);
    let card = card.details(about(podcast));
    match podcast.fee {
        PodcastFee::Free => card,
        PodcastFee::PerEpisode | PodcastFee::Whole => card.badge("付费"),
        PodcastFee::Members => card.badge("会员"),
    }
}

/// What a podcast is about, or else what there is to say of it.
pub fn about(podcast: &PodcastSummary) -> String {
    let text = podcast.description.as_deref().unwrap_or_default();
    let line = text.lines().map(str::trim).find(|line| !line.is_empty());
    line.map_or_else(|| facts(podcast), str::to_owned)
}

pub fn facts(podcast: &PodcastSummary) -> String {
    let count = format!("{} 期", podcast.episode_count);
    match &podcast.category {
        Some(category) => format!("{category} · {count}"),
        None => count,
    }
}

/// Whether the account subscribed to it. `told` is what the service said when
/// the page asked; what the user did since counts more.
pub fn is_subscribed(podcast: &PodcastSummary, told: bool, cx: &App) -> bool {
    let collection = services(cx).collection.read(cx);
    let changed = collection.shelf::<PodcastSummary>().changed(podcast.id.0);
    changed.unwrap_or(told)
}

/// What the button of the headline does.
pub type Play = Rc<dyn Fn(&mut Window, &mut App)>;

pub fn subscribe(podcast: &PodcastSummary, told: bool, cx: &App) -> Button {
    let locked = account::locked(Act::Subscribe, cx);
    let subscribed = locked.is_none() && is_subscribed(podcast, told, cx);
    let (label, icon) = if subscribed {
        ("已订阅", IconName::Check)
    } else {
        ("订阅", IconName::Plus)
    };
    let podcast = podcast.clone();
    Button::new("subscribe", label)
        .icon(icon)
        .locked(locked)
        .on_click(move |_, _, cx| collection::keep(podcast.clone(), !subscribed, cx))
}

/// The same on something that opens the podcast: a click on it never does.
pub fn subscribe_within(button: Button) -> impl IntoElement {
    div()
        .id("subscribe-room")
        .flex_none()
        .on_click(|_, _, cx| cx.stop_propagation())
        .child(button)
}

/// The line that says the most about an episode.
pub fn first_line(episode: &Episode) -> Option<&str> {
    let text = episode.description.as_deref()?;
    text.lines().map(str::trim).find(|line| !line.is_empty())
}

/// A podcast on a chart, at its place. `about` stands under its name.
pub fn chart_row(
    podcast: &PodcastSummary,
    place: u32,
    about: String,
    window: &mut Window,
    cx: &mut App,
) -> EpisodeRow {
    let id = podcast.id;
    let cover = episodes::art(&podcast.artwork, EpisodeRow::cover_size(), window, cx);
    let thing = Thing::from(podcast);
    let for_menu = thing.clone();
    EpisodeRow::new(("podcast", id.0), podcast.title.clone())
        .rank(place)
        .cover(cover)
        .line(LinkText::new("about").text(about))
        .playing(thing.kind.playing(cx))
        .on_open(move |_, _, cx| navigator::go(Route::Podcast(id), cx))
        .on_play(move |_, _, cx| things::play(&thing, cx))
        .menu(move |_, cx| things::menu(&for_menu, cx))
}

/// What people wrote about it. They are asked for when it is first shown.
pub fn comments<P: 'static>(
    kept: &mut Option<Entity<Comments>>,
    thread: Thread,
    room: gpui::Pixels,
    window: &mut Window,
    cx: &mut Context<P>,
) -> gpui::Div {
    let comments = kept
        .get_or_insert_with(|| {
            let comments = cx.new(|cx| Comments::new(thread, window, cx));
            cx.observe(&comments, |_, _, cx| cx.notify()).detach();
            comments
        })
        .clone();
    let width = room.min(px(READ)) - px(2. * metrics::GUTTER);
    comments.update(cx, |comments, _| comments.set_width(width));
    div()
        .max_w(px(READ))
        .pt(px(4.))
        .px(px(metrics::GUTTER))
        .child(comments)
}
