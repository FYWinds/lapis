//! Two weeks somebody listened to music on this machine, for a profile that
//! has nothing yet.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use lapis_model::{AlbumId, Artwork, EpisodeId, Origin, PlaylistId, SongId, Track};
use lapis_store::{
    EpisodeProgress, ListFace, ListProgress, ListSpot, SongPlays, UnfinishedEpisode,
};

use super::backend::now;
use super::home::{DAY, SUGGESTED, playlist, songs};
use super::{albums, podcasts};

static HAS_PAST: AtomicBool = AtomicBool::new(false);

/// Whether something was heard before this run.
pub fn set_past(has: bool) {
    HAS_PAST.store(has, Ordering::Relaxed);
}

/// What was left in the middle, how long was heard on each day, the songs heard
/// most, and episodes left in the middle.
type Past = (
    Vec<ListProgress>,
    [Duration; 14],
    Vec<SongPlays>,
    Vec<UnfinishedEpisode>,
);

/// Two weeks somebody listened to music on this machine.
pub fn past() -> Option<Past> {
    if !HAS_PAST.load(Ordering::Relaxed) {
        return None;
    }
    let now = now();
    let list =
        |origin, face: (Arc<str>, Artwork), song: SongId, index, count, hours: i64| ListProgress {
            origin,
            face: Some(ListFace {
                title: face.0,
                artwork: face.1,
            }),
            spot: ListSpot {
                track: Track::Song(song),
                index,
                count,
                position: Duration::from_secs(70),
            },
            at: now - hours * DAY / 24,
        };
    let album = |id: u64, index: u32, hours: i64| {
        let album = albums::album(AlbumId(id), &albums::Kept::new(std::iter::empty()))
            .expect("there are so many");
        let (summary, count) = (album.summary, album.songs.len() as u32);
        let index = index.min(count - 1);
        let song = album.songs[index as usize].id;
        let face = (summary.title, summary.artwork);
        list(Origin::Album(summary.id), face, song, index, count, hours)
    };
    let some_list = |number: u64, index: u32, hours: i64| {
        let id = PlaylistId(SUGGESTED + number);
        let playlist = playlist(id, now).expect("there are so many");
        let count = playlist.entries.len() as u32;
        let index = index.min(count - 1);
        let song = playlist.entries[index as usize].song;
        let face = (playlist.summary.title, playlist.summary.artwork);
        list(Origin::Playlist(id), face, song, index, count, hours)
    };
    let lists = vec![
        album(12, 3, 1),
        some_list(9, 22, 9),
        album(31, 5, 30),
        some_list(17, 9, 52),
        album(8, 1, 70),
        some_list(40, 6, 90),
    ];
    let minutes = [30, 74, 92, 20, 0, 131, 58, 52, 96, 41, 118, 164, 139, 76];
    let days = minutes.map(|minutes| Duration::from_secs(minutes * 60 + 20));
    let top = songs(70, 12).into_iter().enumerate();
    let top = top
        .map(|(at, song)| SongPlays {
            song: song.id,
            times: 14 - at as u32,
            listened: song.duration * 5,
        })
        .collect();
    let episodes = (0..).filter_map(|number| podcasts::episode(EpisodeId(120 + number * 37), now));
    let heard = [0.42, 0.7, 0.18];
    let unfinished = episodes
        .zip(heard)
        .enumerate()
        .map(|(at, (episode, part))| UnfinishedEpisode {
            progress: EpisodeProgress {
                episode: episode.id,
                podcast: episode.podcast.id,
                position: episode.duration.mul_f32(part),
                duration: episode.duration,
                finished: false,
                at: now - (4 + at as i64 * 26) * DAY / 24,
            },
            episode: Some(episode),
        });
    Some((lists, days, top, unfinished.collect()))
}
