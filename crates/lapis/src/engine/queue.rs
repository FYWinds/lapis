//! What plays, kept for the next time.

use std::{sync::Arc, time::Duration};

use lapis_model::{EpisodeId, Origin, PlayState, PodcastId, Track, UserId};
use lapis_player::queue::Queue;
use lapis_store::{EpisodeProgress, ListSpot, Profile};

use super::{Engine, lock, now};

/// Episodes that are known to go on where they were left. Whoever begins more
/// than this has forgotten the first ones as well.
const PLACES: u32 = 200;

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

/// How far an episode was heard, and by whom.
#[derive(Debug, Clone, Copy)]
pub struct EpisodeSpot {
    pub episode: EpisodeId,
    podcast: PodcastId,
    pub at: Duration,
    length: Duration,
    user: Option<UserId>,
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
            let is_over = position.length.is_some_and(|length| {
                position.at + EpisodeProgress::REST > length
                    && snapshot.queue.upcoming().next().is_none()
            });
            drop(if is_over {
                profile.forget_list(source.origin)
            } else {
                profile.save_list(source.origin, spot)
            });
        }
    }

    /// Has every episode that was begun go on where it was left, however it
    /// comes to be played.
    pub(super) async fn recall_episodes(&self) {
        let begun = match self.profile().unfinished_episodes(PLACES).await {
            Ok(begun) => begun,
            Err(error) => return log::error!("nobody knows where episodes were left: {error}"),
        };
        let snapshot = self.player.snapshot();
        let current = snapshot.queue.current().map(|entry| entry.track);
        let plays = matches!(snapshot.state, PlayState::Playing | PlayState::Loading);
        for one in begun {
            let track = Track::Episode(one.progress.episode);
            // What plays is on its way already.
            if Some(track) != current || !plays {
                self.player.set_start(track, Some(one.progress.resume_at()));
            }
        }
    }

    /// How far the current episode is at this moment, if it is one.
    pub fn episode_spot(&self) -> Option<EpisodeSpot> {
        let position = self.player.position();
        let queue = self.player.snapshot().queue;
        let current = queue.current()?;
        let Track::Episode(episode) = current.track else {
            return None;
        };
        Some(EpisodeSpot {
            episode,
            podcast: current.podcast?,
            at: position.at,
            length: position.length?,
            user: lock(&self.profile).user(),
        })
    }

    /// Writes down how far an episode was heard.
    pub fn keep_episode(&self, spot: &EpisodeSpot) {
        let profile = lock(&self.profile);
        // Somebody else may have signed in since.
        if profile.user() == spot.user {
            drop(profile.save_episode(spot.episode, spot.podcast, spot.at, spot.length));
        }
    }

    /// The same once another track is the current one, and has the episode go
    /// on there. One that was left right at its beginning is where it was
    /// `before`.
    pub fn leave_episode(&self, spot: &EpisodeSpot, before: Option<Duration>) {
        if lock(&self.profile).user() != spot.user {
            return;
        }
        self.keep_episode(spot);
        let start = if spot.at < EpisodeProgress::BEGUN {
            before
        } else {
            (spot.at + EpisodeProgress::REST <= spot.length).then_some(spot.at)
        };
        self.player.set_start(Track::Episode(spot.episode), start);
    }

    /// Both, before the end.
    pub(super) fn keep_all(&self) {
        self.keep_queue();
        self.keep_position();
    }
}
