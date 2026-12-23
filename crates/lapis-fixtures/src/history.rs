//! Recently played items, from various kinds of devices.

use std::collections::HashSet;

use lapis_model::{
    AlbumId, AlbumSummary, DeviceKind, Episode, Played, PlaylistSummary, PodcastSummary, Song,
};

use super::albums;
use super::catalogue::{self, Size, mix};
use super::podcasts::{some_episode, some_podcast};

const MINUTE: i64 = 60_000;

/// Newest first. Most are from today and yesterday, the last ones from two
/// months ago.
fn played<T>(count: u64, pace: i64, now: i64, item: impl Fn(u64) -> Option<T>) -> Vec<Played<T>> {
    let device = |place: u64| match mix(place + 3) % 7 {
        0 | 1 => Some(DeviceKind::Phone),
        2 => Some(DeviceKind::Tablet),
        3 => Some(DeviceKind::Car),
        4 => None,
        _ => Some(DeviceKind::Computer),
    };
    (0..count)
        .filter_map(|place| {
            let back = place as i64;
            Some(Played {
                item: item(place)?,
                at: now - (back * 35 + back * back * 9 / 10) * pace * MINUTE,
                device: device(place),
            })
        })
        .collect()
}

pub fn songs(now: i64) -> Vec<Played<Song>> {
    let mut all = played(310, 1, now, |place| catalogue::some_song(mix(place + 5)));
    let mut seen = HashSet::new();
    all.retain(|played| seen.insert(played.item.id));
    all
}

/// Adds the songs played since the start to the earlier ones. Each song is
/// listed once, at the time it was last played.
pub fn with(heard: Vec<Played<Song>>, before: Vec<Played<Song>>) -> Vec<Played<Song>> {
    let mut seen = HashSet::new();
    let all = heard.into_iter().rev().chain(before);
    all.filter(|played| seen.insert(played.item.id)).collect()
}

pub fn playlists(now: i64) -> Vec<Played<PlaylistSummary>> {
    let all = catalogue::summaries(Size::Usual);
    let mut played = played(all.len() as u64, 90, now, |place| {
        all.get(place as usize).cloned()
    });
    for played in &mut played {
        played.item.song_count = None;
    }
    played
}

pub fn albums(now: i64) -> Vec<Played<AlbumSummary>> {
    played(18, 40, now, |place| {
        let id = AlbumId(1 + mix(place + 7) % catalogue::ALBUMS);
        let summary = albums::summary(id);
        Some(AlbumSummary {
            kind: None,
            released_at: None,
            ..summary
        })
    })
}

pub fn podcasts(now: i64) -> Vec<Played<PodcastSummary>> {
    played(9, 60, now, |place| Some(some_podcast(place, now)))
}

pub fn episodes(now: i64) -> Vec<Played<Episode>> {
    played(26, 20, now, |place| Some(some_episode(place, now)))
}
