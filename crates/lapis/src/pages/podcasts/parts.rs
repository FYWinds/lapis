//! Shared parts of the podcast pages.

use gpui::{App, Context, Pixels, Window, div, prelude::*};
use lapis_model::{Episode, PodcastCategory, PodcastFee, PodcastSummary};
use lapis_store::CacheKey;
use lapis_ui::{Button, Card, CardShape, EpisodeRow, IconName, LinkText};

use crate::data::asked::{Asked, DAY, HOUR};
use crate::data::collection;
use crate::services::services;
use crate::shell::account::{self, Act};
use crate::shell::navigator;
use crate::shell::route::Route;
use crate::text::{common, podcasts};
use crate::things::cards;
use crate::things::episodes;
use crate::things::{self, Thing};

pub fn categories(cx: &mut Context<Asked<Vec<PodcastCategory>>>) -> Asked<Vec<PodcastCategory>> {
    Asked::lasting(
        DAY,
        CacheKey::podcast_categories,
        |service| service.podcast_categories(),
        cx,
    )
}

pub fn top_podcasts(cx: &mut Context<Asked<Vec<PodcastSummary>>>) -> Asked<Vec<PodcastSummary>> {
    Asked::lasting(
        HOUR,
        CacheKey::top_podcasts,
        |service| service.top_podcasts(),
        cx,
    )
}

pub fn top_episodes(cx: &mut Context<Asked<Vec<Episode>>>) -> Asked<Vec<Episode>> {
    Asked::lasting(
        HOUR,
        CacheKey::top_episodes,
        |service| service.top_episodes(),
        cx,
    )
}

/// A podcast card with a description. `fresh` is the number of episodes released
/// since the user last looked.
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
        PodcastFee::PerEpisode | PodcastFee::Whole => card.badge(common::paid()),
        PodcastFee::Members => card.badge(common::member()),
    }
}

/// The first line of the description, or [`facts`] if there is none.
pub fn about(podcast: &PodcastSummary) -> String {
    let text = podcast.description.as_deref().unwrap_or_default();
    let line = text.lines().map(str::trim).find(|line| !line.is_empty());
    line.map_or_else(|| facts(podcast), str::to_owned)
}

pub fn facts(podcast: &PodcastSummary) -> String {
    let count = common::episodes(podcast.episode_count);
    match &podcast.category {
        Some(category) => format!("{category} · {count}"),
        None => count,
    }
}

/// Whether the account is subscribed to the podcast. `told` is what the service
/// reported when the page loaded. A later change by the user takes precedence.
pub fn is_subscribed(podcast: &PodcastSummary, told: bool, cx: &App) -> bool {
    let collection = services(cx).collection.read(cx);
    let changed = collection.shelf::<PodcastSummary>().changed(podcast.id.0);
    changed.unwrap_or(told)
}

pub fn subscribe(podcast: &PodcastSummary, told: bool, cx: &App) -> Button {
    let locked = account::locked(Act::Subscribe, cx);
    let subscribed = locked.is_none() && is_subscribed(podcast, told, cx);
    let (label, icon) = if subscribed {
        (common::subscribed(), IconName::Check)
    } else {
        (podcasts::subscribe(), IconName::Plus)
    };
    let podcast = podcast.clone();
    Button::new("subscribe", label)
        .icon(icon)
        .locked(locked)
        .on_click(move |_, _, cx| collection::keep(podcast.clone(), !subscribed, cx))
}

/// Wraps a button inside a clickable element, so that clicking the button never
/// opens the podcast.
pub fn subscribe_within(button: Button) -> impl IntoElement {
    div()
        .id("subscribe-room")
        .flex_none()
        .on_click(|_, _, cx| cx.stop_propagation())
        .child(button)
}

/// The first non-empty line of the episode description.
pub fn first_line(episode: &Episode) -> Option<&str> {
    let text = episode.description.as_deref()?;
    text.lines().map(str::trim).find(|line| !line.is_empty())
}

/// A podcast in a chart, ranked `place`. `about` is shown below its title.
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
