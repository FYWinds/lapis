mod returning;
mod roaming;
mod rules;
mod saving;
mod shuffling;
mod undoing;
mod walk;

use lapis_model::{EpisodeId, Origin, PlaylistId, PodcastId};

use super::*;
use crate::testing::number as id;

const BLOCKED: Playability = Playability::Blocked(Block::NoCopyright);

fn song(id: u64) -> Track {
    Track::Song(SongId(id))
}

fn episode(id: u64) -> Track {
    Track::Episode(EpisodeId(id))
}

fn candidates(ids: impl IntoIterator<Item = u64>) -> Vec<Candidate> {
    ids.into_iter().map(|id| SongId(id).into()).collect()
}

fn judged(id: u64, play: Playability) -> Candidate {
    Candidate {
        track: song(id),
        play: Some(play),
        podcast: None,
    }
}

fn playlist(id: u64) -> Source {
    Source {
        origin: Origin::Playlist(PlaylistId(id)),
        name: format!("playlist {id}").into(),
        scene: Scene::Liked,
    }
}

/// A queue in the given mode that plays `list` from index `start`.
fn playing(mode: PlayMode, list: impl IntoIterator<Item = u64>, start: usize) -> Queue {
    let mut queue = Queue::new(7);
    queue.set_mode(mode);
    let step = queue.play(candidates(list), Some(start), playlist(1));
    assert!(matches!(step, Ok(Step::Play(_))));
    queue
}

fn pick(id: u64, recommended: bool) -> Pick {
    Pick {
        song: SongId(id),
        play: None,
        recommended,
        alg: Some(format!("alg {id}").into()),
    }
}

fn picks(ids: impl IntoIterator<Item = u64>) -> Option<Vec<Pick>> {
    Some(ids.into_iter().map(|id| pick(id, true)).collect())
}

fn now(queue: &Queue) -> u64 {
    id(queue.current().expect("a current track").track)
}

fn upcoming(queue: &Queue) -> Vec<u64> {
    queue.upcoming().map(|entry| id(entry.track)).collect()
}

fn line(queue: &Queue) -> Vec<u64> {
    queue.line().map(|entry| id(entry.track)).collect()
}

/// The first place of a song in the line.
fn in_line(queue: &Queue, id: u64) -> Spot {
    queue.line.find(song(id)).expect("it waits").spot()
}

fn in_list(id: u64) -> Spot {
    Spot::List(song(id))
}

fn play(id: u64) -> Step {
    Step::Play(song(id))
}
