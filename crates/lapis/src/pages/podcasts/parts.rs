//! What the pages about podcasts have in common.

use gpui::{App, AppContext as _, Context, Entity, Window, div, prelude::*, px};
use lapis_model::{Episode, PodcastSummary, Thread};
use lapis_ui::{Button, EpisodeRow, IconName, LinkText, metrics};

use crate::account::{self, Act};
use crate::collection;
use crate::comments::Comments;
use crate::episodes;
use crate::navigator;
use crate::route::Route;
use crate::services::services;
use crate::things::{self, Thing};

/// No line of a comment is wider.
const READ: f32 = 760.;

/// Whether the account subscribed to it. `told` is what the service said when
/// the page asked; what the user did since counts more.
pub fn is_subscribed(podcast: &PodcastSummary, told: bool, cx: &App) -> bool {
    let collection = services(cx).collection.read(cx);
    let changed = collection.shelf::<PodcastSummary>().changed(podcast.id.0);
    changed.unwrap_or(told)
}

pub fn subscribe(podcast: &PodcastSummary, told: bool, cx: &App) -> Button {
    let subscribed = is_subscribed(podcast, told, cx);
    let (label, icon) = if subscribed {
        ("已订阅", IconName::Check)
    } else {
        ("订阅", IconName::Plus)
    };
    let podcast = podcast.clone();
    Button::new("subscribe", label)
        .icon(icon)
        .locked(account::locked(Act::Subscribe, cx))
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            collection::keep(podcast.clone(), !subscribed, cx);
        })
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
