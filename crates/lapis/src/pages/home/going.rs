//! Unfinished playlists, albums and podcast episodes that can be resumed, from
//! the local listening history.

use std::sync::Arc;
use std::time::Duration;

use gpui::{App, SharedString};
use lapis_model::{Artwork, Episode, Origin, Track};
use lapis_store::{ListProgress, UnfinishedEpisode};
use lapis_ui::format::length;

use super::data::HomeData;
use crate::data::charts;
use crate::services::services;
use crate::shell::route::Route;
use crate::text::home as text;
use crate::things::episodes;
use crate::things::{self, Kind, Summary, Thing};

#[derive(Clone)]
pub enum What {
    List {
        thing: Thing,
        track: Track,
        /// Position of the track in the list, or in the playback order if
        /// `shuffled` is set, starting at one.
        number: u32,
        shuffled: bool,
    },
    Episode(Arc<Episode>),
}

/// An unfinished item.
#[derive(Clone)]
pub struct Left {
    pub what: What,
    moment: Duration,
    /// Fraction of the whole item that was played.
    pub part: f32,
    /// When it was last played, in milliseconds since the epoch.
    pub at: i64,
}

fn list(list: &ListProgress, cx: &App) -> Option<Left> {
    let face = list.face.clone()?;
    let kind = match list.origin {
        Origin::Playlist(id) => match charts::playlist_route(id, cx) {
            Route::Chart(id) => Kind::Chart(id),
            _ => Kind::Playlist(id),
        },
        Origin::Album(id) => Kind::Album(id),
        // Podcast episodes are resumed individually.
        _ => return None,
    };
    let spot = list.spot;
    let length = match spot.track {
        Track::Song(id) => (services(cx).songs.read(cx).song(id)).map(|song| song.duration),
        _ => None,
    };
    let within = length.map_or(0.5, |length| {
        spot.position.as_secs_f32() / length.as_secs_f32().max(1.)
    });
    Some(Left {
        what: What::List {
            thing: Thing {
                kind,
                title: face.title,
                artwork: face.artwork,
                summary: Summary::Unknown,
            },
            track: spot.track,
            number: spot.index + 1,
            shuffled: spot.shuffled,
        },
        moment: spot.position,
        part: ((spot.index as f32 + within.min(1.)) / spot.count.max(1) as f32).min(1.),
        at: list.at,
    })
}

fn episode(it: &UnfinishedEpisode) -> Option<Left> {
    let episode = it.episode.clone()?;
    let (position, whole) = (it.progress.position, it.progress.duration);
    Some(Left {
        what: What::Episode(Arc::new(episode)),
        moment: position,
        part: (position.as_secs_f32() / whole.as_secs_f32().max(1.)).min(1.),
        at: it.progress.at,
    })
}

/// All unfinished items, latest first. `None` until the history is loaded.
pub fn all(data: &HomeData, cx: &App) -> Option<Vec<Left>> {
    let (past, unfinished) = (data.past.as_ref()?, data.unfinished.as_ref()?);
    let lists = past.lists.iter().filter_map(|it| list(it, cx));
    let mut all: Vec<_> = lists.chain(unfinished.iter().filter_map(episode)).collect();
    all.sort_by_key(|left| std::cmp::Reverse(left.at));
    Some(all)
}

impl Left {
    pub fn title(&self) -> SharedString {
        match &self.what {
            What::List { thing, .. } => thing.title.clone().into(),
            What::Episode(episode) => episode.title.clone().into(),
        }
    }

    pub fn is_talk(&self) -> bool {
        matches!(self.what, What::Episode(_))
    }

    pub fn artwork(&self) -> (Artwork, u64) {
        match &self.what {
            What::List { thing, .. } => (thing.artwork.clone(), seed(thing.kind)),
            What::Episode(episode) => (episode.artwork.clone(), episode.podcast.id.0),
        }
    }

    /// Short text for the position where playback stopped.
    pub fn short(&self) -> String {
        match &self.what {
            What::List {
                number,
                shuffled: true,
                ..
            } => text::left_at_shuffled(number),
            What::List { number, .. } => text::left_at(number),
            What::Episode(episode) => {
                let rest = episode.duration.saturating_sub(self.moment);
                text::time_left(length(rest))
            }
        }
    }

    /// Longer version of [`Self::short`], for a separate line.
    pub fn note(&self, cx: &App) -> String {
        match &self.what {
            What::List {
                track,
                number,
                shuffled,
                ..
            } => {
                let song = match track {
                    Track::Song(id) => services(cx).songs.read(cx).song(*id),
                    _ => None,
                };
                match song {
                    Some(song) if *shuffled => text::left_at_song_shuffled(number, &song.title),
                    Some(song) => text::left_at_song(number, &song.title),
                    None => self.short(),
                }
            }
            What::Episode(episode) => format!("{} · {}", episode.podcast.title, self.short()),
        }
    }

    pub fn playing(&self, cx: &App) -> Option<bool> {
        match &self.what {
            What::List { thing, .. } => thing.kind.playing(cx),
            What::Episode(episode) => episodes::playing(episode.id, cx),
        }
    }

    /// Whether it can be played without a network connection.
    pub fn is_here(&self, cx: &App) -> bool {
        let track = match &self.what {
            What::List { track, .. } => *track,
            What::Episode(episode) => Track::Episode(episode.id),
        };
        services(cx).engine.file_of(track).is_some()
    }

    /// Resumes at the saved position, or toggles playback if this is already
    /// the current source.
    pub fn toggle(&self, cx: &mut App) {
        if self.playing(cx).is_some() {
            return services(cx).playback.read(cx).toggle(cx);
        }
        match &self.what {
            What::List { thing, track, .. } => things::go_on(thing, *track, self.moment, cx),
            What::Episode(episode) => {
                let source = episodes::source(episode.podcast.id, &episode.podcast.title);
                episodes::Group::new([episode.clone()], source).play_from(0, self.moment, cx);
            }
        }
    }
}

fn seed(kind: Kind) -> u64 {
    match kind {
        Kind::Playlist(id) | Kind::Chart(id) => id.0,
        Kind::Album(id) => id.0,
        _ => 0,
    }
}
