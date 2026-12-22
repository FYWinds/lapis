//! What was left in the middle: playlists, albums and episodes of podcasts to
//! go on with, from the records of this machine.

use std::sync::Arc;
use std::time::Duration;

use gpui::{App, SharedString};
use lapis_model::{Artwork, Episode, Origin, Track};
use lapis_store::{ListProgress, UnfinishedEpisode};
use lapis_ui::format::length;

use super::data::HomeData;
use crate::listened;
use crate::services::services;
use crate::things::{self, Kind, Summary, Thing};
use crate::{episodes, route::Route};

#[derive(Clone)]
enum What {
    List {
        thing: Thing,
        track: Track,
        /// Counted from one.
        number: u32,
    },
    Episode(Arc<Episode>),
}

/// One of them.
#[derive(Clone)]
pub struct Left {
    what: What,
    moment: Duration,
    /// How much of all of it was heard.
    pub part: f32,
    /// When, in milliseconds since the epoch.
    pub at: i64,
}

fn list(list: &ListProgress, cx: &App) -> Option<Left> {
    let face = list.face.clone()?;
    let kind = match list.origin {
        Origin::Playlist(id) => match things::playlist_route(id, cx) {
            Route::Chart(id) => Kind::Chart(id),
            _ => Kind::Playlist(id),
        },
        Origin::Album(id) => Kind::Album(id),
        // Its episodes are gone on with, each by itself.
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

/// All of them, the latest first. `None` until that is known.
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

    pub fn thing(&self) -> Option<&Thing> {
        match &self.what {
            What::List { thing, .. } => Some(thing),
            What::Episode(_) => None,
        }
    }

    pub fn episode(&self) -> Option<&Arc<Episode>> {
        match &self.what {
            What::List { .. } => None,
            What::Episode(episode) => Some(episode),
        }
    }

    pub fn route(&self) -> Route {
        match &self.what {
            What::List { thing, .. } => thing.kind.route(),
            What::Episode(episode) => Route::Episode(episode.id),
        }
    }

    /// How long there is still to hear, of an episode.
    pub fn rest(&self) -> Option<String> {
        self.episode()
            .map(|episode| length(episode.duration.saturating_sub(self.moment)))
    }

    /// Where it was left, in few words.
    pub fn short(&self) -> String {
        match (&self.what, self.rest()) {
            (What::List { number, .. }, _) => format!("第 {number} 首"),
            (_, rest) => format!("还剩 {}", rest.unwrap_or_default()),
        }
    }

    /// The same in a line of its own.
    pub fn note(&self, cx: &App) -> String {
        match &self.what {
            What::List { track, .. } => {
                let song = match track {
                    Track::Song(id) => services(cx).songs.read(cx).song(*id),
                    _ => None,
                };
                match song {
                    Some(song) => format!("{}《{}》", self.short(), song.title),
                    None => self.short(),
                }
            }
            What::Episode(episode) => format!("{} · {}", episode.podcast.title, self.short()),
        }
    }

    pub fn playing(&self, cx: &App) -> Option<bool> {
        match &self.what {
            What::List { thing, .. } => thing.kind.playing(cx),
            What::Episode(episode) => listened::is_playing(episode.id, cx),
        }
    }

    /// Whether the network is not needed for it.
    pub fn is_here(&self, cx: &App) -> bool {
        let track = match &self.what {
            What::List { track, .. } => *track,
            What::Episode(episode) => Track::Episode(episode.id),
        };
        let downloads = services(cx).engine.downloads().state();
        downloads.file_of(track).is_some()
    }

    /// Goes on where it was left, or pauses.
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
