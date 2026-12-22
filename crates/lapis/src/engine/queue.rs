//! What plays, kept for the next time.

use std::{sync::Arc, time::Duration};

use lapis_model::{Origin, PlayState, Track};
use lapis_player::queue::{Candidate, Queue, Refused, Source};
use lapis_store::{ListSpot, Profile};
use serde::{Deserialize, Serialize};

use super::{Engine, lock, now};

/// The queue as it is in the records. Its owner is the profile.
pub struct Kept {
    /// The one that was written last.
    pub queue: Option<Arc<Queue>>,
    /// The list it was started with, for how far that has come. The queue itself
    /// may have other tracks in it by now, and leaves some out from the start.
    pub list: Arc<[Track]>,
}

#[derive(Serialize)]
struct ToSave<'a> {
    queue: &'a Queue,
    list: &'a [Track],
}

#[derive(Deserialize)]
struct Saved {
    queue: Queue,
    list: Vec<Track>,
}

/// A queue to go on with.
pub struct Restored {
    pub queue: Queue,
    pub at: Duration,
    pub list: Arc<[Track]>,
}

impl Restored {
    pub async fn from(profile: &Profile) -> Self {
        let saved = profile.queue().await.unwrap_or_else(|error| {
            log::error!("the queue of the last time cannot be read: {error}");
            None
        });
        let read = saved.and_then(|saved| {
            let read = serde_json::from_slice::<Saved>(&saved.data);
            read.inspect_err(|error| log::error!("the saved queue makes no sense: {error}"))
                .ok()
                .map(|read| (read, saved.position))
        });
        let Some((Saved { mut queue, list }, at)) = read else {
            return Self {
                queue: Queue::new(fastrand::u64(..)),
                at: Duration::ZERO,
                list: Arc::default(),
            };
        };
        queue.expire_roam(now());
        Self {
            queue,
            at,
            list: list.into(),
        }
    }
}

/// Writes it down for whoever `profile` belongs to.
pub fn save(profile: &Profile, queue: &Queue, list: &[Track], at: Duration) {
    match serde_json::to_vec(&ToSave { queue, list }) {
        // It is written whether or not anybody waits.
        Ok(data) => drop(profile.save_queue(data, at)),
        Err(error) => log::error!("the queue cannot be saved: {error}"),
    }
}

impl Engine {
    /// Starts a list; see [`Queue::play`]. Going on from there is up to
    /// [`Engine::player`].
    pub fn play(
        &self,
        list: Vec<Candidate>,
        start: Option<usize>,
        source: Source,
    ) -> Result<(), Refused> {
        let tracks = list.iter().map(|candidate| candidate.track).collect();
        let mut kept = lock(&self.kept);
        self.player.play(list, start, source)?;
        kept.list = tracks;
        Ok(())
    }

    /// Writes the queue down if it is another one by now. To be called when the
    /// player tells about a change. A long queue takes a moment: not for the
    /// interface thread.
    pub fn keep_queue(&self) {
        let mut kept = lock(&self.kept);
        let queue = self.player.snapshot().queue;
        if !kept
            .queue
            .as_ref()
            .is_some_and(|old| Arc::ptr_eq(old, &queue))
        {
            let at = self.player.position().at;
            save(&lock(&self.profile), &queue, &kept.list, at);
            kept.queue = Some(queue);
        }
    }

    /// Writes down how far everything has come: the queue, the episode, the
    /// list. To be called every few seconds while something plays.
    pub fn keep_position(&self) {
        let kept = lock(&self.kept);
        let snapshot = self.player.snapshot();
        let position = self.player.position();
        let profile = lock(&self.profile);
        drop(profile.save_position(position.at));

        let Some(current) = snapshot.queue.current() else {
            return;
        };
        let Some(source) = current
            .source
            .filter(|_| snapshot.state == PlayState::Playing)
        else {
            return;
        };
        match (source.origin, current.track) {
            (Origin::Podcast(podcast), Track::Episode(episode)) => {
                if let Some(length) = position.length {
                    drop(profile.save_episode(episode, podcast, position.at, length));
                }
            }
            (Origin::Playlist(_) | Origin::Album(_), track) => {
                // One that was added from another list says nothing about this.
                let is_of_list = snapshot.queue.source() == Some(source);
                let index = kept.list.iter().position(|&other| other == track);
                if let Some(index) = index.filter(|_| is_of_list) {
                    let spot = ListSpot {
                        track,
                        index: index as u32,
                        count: kept.list.len() as u32,
                        position: position.at,
                    };
                    drop(profile.save_list(source.origin, spot));
                }
            }
            _ => {}
        }
    }

    /// Both, before the end.
    pub(super) fn keep_all(&self) {
        self.keep_queue();
        self.keep_position();
    }
}
