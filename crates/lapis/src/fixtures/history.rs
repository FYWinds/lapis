//! What was played lately, on all kinds of machines.

use std::collections::HashSet;

use lapis_model::{
    AlbumId, AlbumSummary, DeviceKind, Episode, EpisodeId, Played, PlaylistSummary, PodcastSummary,
    Song,
};

use super::albums;
use super::catalogue::{self, Size, mix};
use super::waves;

const MINUTE: i64 = 60_000;

/// The latest first: most of them today and yesterday, the last ones from two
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
    played(9, 60, now, |place| Some(waves::podcast(place + 1)))
}

pub fn episodes(now: i64) -> Vec<Played<Episode>> {
    played(26, 20, now, |place| {
        Some(waves::episode(EpisodeId(40 + mix(place) % 400)))
    })
}
