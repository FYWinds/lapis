mod list;
mod modes;
mod random;
mod roaming;
mod saving;

use lapis_model::{EpisodeId, Origin, PlaylistId};

use super::*;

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
    }
}

fn playlist(id: u64) -> Source {
    Source {
        origin: Origin::Playlist(PlaylistId(id)),
        name: format!("playlist {id}").into(),
        scene: Scene::Liked,
    }
}

/// A queue in some mode that plays `list` from the song at `start`.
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

fn id(track: Track) -> u64 {
    match track {
        Track::Song(id) => id.0,
        Track::Episode(id) => id.0,
    }
}

fn now(queue: &Queue) -> u64 {
    id(queue.current().expect("something plays").track)
}

fn upcoming(queue: &Queue) -> Vec<u64> {
    queue.upcoming().map(|entry| id(entry.track)).collect()
}

fn play(id: u64) -> Step {
    Step::Play(song(id))
}
