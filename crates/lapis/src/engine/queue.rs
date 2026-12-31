//! Saves and restores the queue and the playback positions.

use std::{sync::Arc, time::Duration};

use lapis_model::{EpisodeId, Origin, PlayState, PodcastId, Track, UserId};
use lapis_player::{
    Paused,
    queue::{Queue, RECENT},
};
use lapis_store::{EpisodeProgress, ListSpot, Profile};

use super::{Engine, lock};

/// How many unfinished episodes resume where they were left. Someone who has
/// started more than this no longer remembers the oldest ones.
const PLACES: u32 = 200;

/// Returns the saved queue, or an empty one.
pub async fn restore(profile: &Profile) -> Paused {
    let saved = profile.queue().await.unwrap_or_else(|error| {
        log::error!("the saved queue cannot be read: {error}");
        None
    });
    let read = saved.and_then(|saved| {
        let queue = serde_json::from_slice::<Queue>(&saved.data)
            .inspect_err(|error| log::error!("the saved queue is invalid: {error}"))
            .ok()?;
        Some(Paused {
            queue: queue.into(),
            at: saved.position,
        })
    });
    read.unwrap_or_else(|| Queue::new(fastrand::u64(..)).into())
}

/// Saves the queue in `profile`.
pub fn save(profile: &Profile, queue: &Queue, at: Duration) {
    match serde_json::to_vec(queue) {
        // It is saved whether or not the result is awaited.
        Ok(data) => drop(profile.save_queue(data, at)),
        Err(error) => log::error!("the queue cannot be saved: {error}"),
    }
}

/// The playback position of an episode, and the user who listened to it.
#[derive(Debug, Clone, Copy)]
pub struct EpisodeSpot {
    pub episode: EpisodeId,
    podcast: Option<PodcastId>,
    pub at: Duration,
    /// Unknown until the audio is loaded.
    length: Option<Duration>,
    user: Option<UserId>,
}

impl Engine {
    /// Saves the queue if it has changed, and forgets the position in a list that
    /// was played to its end. Call when the player reports a change. Do not call
    /// on the UI thread, because a long queue takes a moment.
    pub fn keep_queue(&self) {
        let mut kept = lock(&self.kept);
        let queue = self.player.snapshot().queue;
        if !kept.as_ref().is_some_and(|old| Arc::ptr_eq(old, &queue)) {
            let at = self.player.position().at;
            let profile = self.profile();
            save(&profile, &queue, at);
            if queue.is_played_through()
                && let Some(source) = queue.source()
            {
                drop(profile.forget_list(source.origin));
            }
            *kept = Some(queue);
        }
    }

    /// Saves the position in the current track, episode and list. Call every few
    /// seconds during playback.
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
        // A track the user added has no place in the list, and says nothing
        // about the progress through it.
        if let (Some(place), Some(source)) = (snapshot.queue.place(), current.source)
            && matches!(source.origin, Origin::Playlist(_) | Origin::Album(_))
            // `keep_queue` removes these.
            && !snapshot.queue.is_played_through()
        {
            let spot = ListSpot {
                track: current.track,
                index: place.index,
                count: place.count,
                shuffled: place.shuffled,
                position: position.at,
            };
            let is_over = snapshot.queue.is_last()
                && (position.length)
                    .is_some_and(|length| position.at + EpisodeProgress::REST > length);
            drop(if is_over {
                profile.forget_list(source.origin)
            } else {
                profile.save_list(source.origin, spot)
            });
        }
    }

    /// Makes every unfinished episode resume where it was left, no matter how
    /// its playback is started.
    pub(super) async fn recall_episodes(&self) {
        let begun = match self.profile().unfinished_episodes(PLACES).await {
            Ok(begun) => begun,
            Err(error) => return log::error!("the episode positions cannot be read: {error}"),
        };
        let snapshot = self.player.snapshot();
        let current = snapshot.queue.current().map(|entry| entry.track);
        let plays = matches!(snapshot.state, PlayState::Playing | PlayState::Loading);
        for one in begun {
            let track = Track::Episode(one.progress.episode);
            // A track that is already playing keeps its position.
            if Some(track) != current || !plays {
                self.player.set_start(track, Some(one.progress.resume_at()));
            }
        }
    }

    /// Tells the player which songs were heard in the last few days, so that it
    /// does not shuffle them to the front.
    pub(super) async fn recall_heard(&self) {
        match self.profile().last_played(RECENT).await {
            Ok(heard) => self.player.recall_heard(heard),
            Err(error) => log::error!("the last plays cannot be read: {error}"),
        }
    }

    /// The position in the current track if it is an episode.
    pub fn episode_spot(&self) -> Option<EpisodeSpot> {
        let position = self.player.position();
        let queue = self.player.snapshot().queue;
        let current = queue.current()?;
        let Track::Episode(episode) = current.track else {
            return None;
        };
        Some(EpisodeSpot {
            episode,
            podcast: current.podcast,
            at: position.at,
            length: position.length,
            user: lock(&self.profile).user(),
        })
    }

    /// Saves the position in an episode.
    pub fn keep_episode(&self, spot: &EpisodeSpot) {
        let (Some(podcast), Some(length)) = (spot.podcast, spot.length) else {
            return;
        };
        let profile = lock(&self.profile);
        // Another account may have signed in since.
        if profile.user() == spot.user {
            drop(profile.save_episode(spot.episode, podcast, spot.at, length));
        }
    }

    /// Does the same once another track is the current one, and makes the
    /// episode resume there. If it was left right after its beginning, it
    /// resumes at `before` instead.
    pub fn leave_episode(&self, spot: &EpisodeSpot, before: Option<Duration>) {
        if lock(&self.profile).user() != spot.user {
            return;
        }
        self.keep_episode(spot);
        let start = if spot.at < EpisodeProgress::BEGUN {
            before
        } else {
            let is_over = |length| spot.at + EpisodeProgress::REST > length;
            (!spot.length.is_some_and(is_over)).then_some(spot.at)
        };
        self.player.set_start(Track::Episode(spot.episode), start);
    }

    /// Saves the queue and the position before the engine shuts down.
    pub(super) fn keep_all(&self) {
        self.keep_queue();
        self.keep_position();
    }
}
