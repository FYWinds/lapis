//! What plays, kept for the next time.

use std::{sync::Arc, time::Duration};

use lapis_model::{Origin, PlayState, Track};
use lapis_player::queue::Queue;
use lapis_store::{ListSpot, Profile};

use super::{Engine, lock, now};

/// A queue to go on with.
pub struct Restored {
    pub queue: Queue,
    pub at: Duration,
}

impl Restored {
    pub async fn from(profile: &Profile) -> Self {
        let saved = profile.queue().await.unwrap_or_else(|error| {
            log::error!("the queue of the last time cannot be read: {error}");
            None
        });
        let read = saved.and_then(|saved| {
            serde_json::from_slice::<Queue>(&saved.data)
                .inspect_err(|error| log::error!("the saved queue makes no sense: {error}"))
                .ok()
                .map(|queue| (queue, saved.position))
        });
        let Some((mut queue, at)) = read else {
            return Self {
                queue: Queue::new(fastrand::u64(..)),
                at: Duration::ZERO,
            };
        };
        queue.expire_roam(now());
        Self { queue, at }
    }
}

/// Writes it down for whoever `profile` belongs to.
pub fn save(profile: &Profile, queue: &Queue, at: Duration) {
    match serde_json::to_vec(queue) {
        // It is written whether or not anybody waits.
        Ok(data) => drop(profile.save_queue(data, at)),
        Err(error) => log::error!("the queue cannot be saved: {error}"),
    }
}

impl Engine {
    /// Writes the queue down if it is another one by now. To be called when the
    /// player tells about a change. A long queue takes a moment: not for the
    /// interface thread.
    pub fn keep_queue(&self) {
        let mut kept = lock(&self.kept);
        let queue = self.player.snapshot().queue;
        if !kept.as_ref().is_some_and(|old| Arc::ptr_eq(old, &queue)) {
            let at = self.player.position().at;
            save(&lock(&self.profile), &queue, at);
            *kept = Some(queue);
        }
    }

    /// Writes down how far everything has come: the queue, the episode, the
    /// list. To be called every few seconds while something plays.
    pub fn keep_position(&self) {
        let _kept = lock(&self.kept);
        let snapshot = self.player.snapshot();
        let position = self.player.position();
        let profile = lock(&self.profile);
        drop(profile.save_position(position.at));

        let Some(current) = snapshot.queue.current() else {
            return;
        };
        if snapshot.state != PlayState::Playing {
            return;
        }
        if let (Track::Episode(episode), Some(podcast), Some(length)) =
            (current.track, current.podcast, position.length)
        {
            drop(profile.save_episode(episode, podcast, position.at, length));
        }
        // One that was added by hand has no place, and says nothing about how
        // far the list has come.
        if let (Some((index, count)), Some(source)) = (snapshot.queue.place(), current.source)
            && matches!(source.origin, Origin::Playlist(_) | Origin::Album(_))
        {
            let spot = ListSpot {
                track: current.track,
                index,
                count,
                position: position.at,
            };
            drop(profile.save_list(source.origin, spot));
        }
    }

    /// Both, before the end.
    pub(super) fn keep_all(&self) {
        self.keep_queue();
        self.keep_position();
    }
}
