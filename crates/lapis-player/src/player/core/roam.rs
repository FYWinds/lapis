//! Playback of recommended songs: roaming and heartbeat mode.

use lapis_model::{ArtistId, DislikeAbout, DislikeReason, Pick, Picks, Roamed};

use super::*;
use crate::{
    player::SetbackKind,
    queue::{Heartbeat, Seed},
};

pub(super) struct Disliked {
    song: SongId,
    reason: DislikeReason,
    telling: Task<()>,
}

impl Core {
    pub fn start_roam(&mut self, like: Vec<SongId>) {
        let was_roaming = self.queue.is_roaming();
        let left = self.leaving(ReplacedBy::List, false);
        self.step(|queue| queue.start_roam(like));
        if !was_roaming && self.queue.is_roaming() {
            self.replaced(left);
        }
        if matches!(self.now, Now::OutOfSongs { failed: Some(_) }) {
            // An earlier request for more songs failed. Try again.
            self.resume();
        }
    }

    /// Loads the first songs before the user starts roaming.
    pub fn prepare_roam(&mut self, like: Vec<SongId>) {
        if self.queue().prepare_roam(like) {
            self.ask_for_songs();
        }
    }

    pub(super) fn ask_for_songs(&mut self) {
        let like = self.queue.roam().like();
        if self.jobs.contains_key(&Errand::Songs) && self.asked_like == like {
            return;
        }
        // The response to a request with other seed songs is no longer useful.
        let (like, backend) = (like.to_vec(), self.fetcher.backend.clone());
        self.asked_like.clone_from(&like);
        let work = async move { backend.roam(like).await };
        self.later(Errand::Songs, work, Self::restocked);
    }

    fn restocked(&mut self, answer: Result<Picks>) {
        let (picks, error) = self.take_in(answer);
        let now = self.clock.wall();
        let was_roaming = self.queue.is_roaming();
        let left = self.leaving(ReplacedBy::List, false);
        let step = self.queue().restock(picks, now);
        if !was_roaming && self.queue.is_roaming() {
            self.replaced(left);
        }
        match step {
            Step::Restock => self.ask_for_songs(),
            Step::Stop => {
                let error = error.unwrap_or_else(nothing);
                if self.is_out_of_songs() {
                    // There is nothing else to play, so this is a playback error
                    // and not a setback.
                    self.note_loss(&error);
                    self.set_now(Now::OutOfSongs {
                        failed: Some(error),
                    });
                } else {
                    self.set_back(SetbackKind::Roam, error);
                }
            }
            step => {
                // While roaming with songs left, the next track retries anyway.
                if !self.queue.is_roaming() && self.queue.roam().current().is_none() {
                    self.set_back(SetbackKind::Roam, error.unwrap_or_else(nothing));
                }
                // Starting to roam is a user action, continuing is not.
                let goes_on = was_roaming && self.is_out_of_songs();
                self.obey(step, if goes_on { By::Itself } else { By::User });
            }
        }
        self.plan();
    }

    /// Stops playback until more songs arrive.
    pub(super) fn wait_for_songs(&mut self, by: By) {
        if by == By::User {
            self.replace_preview();
            self.reporter.ended(PlayEnd::Skipped);
            self.start_afresh();
            self.unpause();
        }
        self.close();
        self.from = Duration::ZERO;
        self.set_now(Now::OutOfSongs { failed: None });
    }

    /// The current song, if it was recommended while roaming.
    fn roamed(&self) -> Option<Roamed> {
        if !self.queue.is_roaming() || self.is_out_of_songs() {
            return None;
        }
        let entry = self.queue.current()?;
        match entry.track {
            Track::Song(song) if entry.source.is_none() => Some(Roamed {
                song,
                alg: entry.alg.cloned(),
            }),
            _ => None,
        }
    }

    pub fn next(&mut self) {
        let left = self.roamed();
        let listened = self.reporter.listened();
        let now = self.clock.wall();
        let step = self.queue().next(now);
        if step != Step::Stay
            && let Some(left) = left
        {
            self.skipped(left, listened);
        }
        self.obey(step, By::User);
        self.plan();
    }

    fn skipped(&self, song: Roamed, listened: Duration) {
        let backend = self.fetcher.backend.clone();
        let work = async move {
            if let Err(error) = backend.skip_roamed(song, listened).await {
                log::warn!("failed to report a skipped song: {error}");
            }
        };
        self.executor.spawn(work).detach();
    }

    pub fn dislike(&mut self, reason: DislikeReason) -> bool {
        let Some(song) = self.roamed() else {
            return false;
        };
        let song_id = song.song;
        let listened = self.reporter.listened();
        let now = self.clock.wall();
        let picked = &self.picked;
        let disliked = match reason.about {
            DislikeAbout::Artist => picked.get(&song.song),
            DislikeAbout::Song => None,
        };
        let by = |id: ArtistId, song: &Song| song.artists.iter().any(|it| it.id == Some(id));
        let goes = |track| {
            let Track::Song(other) = track else {
                return false;
            };
            let (Some(disliked), Some(other)) = (disliked, picked.get(&other)) else {
                return false;
            };
            let mut named = disliked.artists.iter().filter_map(|artist| artist.id);
            named.any(|id| by(id, other))
        };
        let step = Arc::make_mut(&mut self.queue).dislike(now, goes);
        if step == Step::Stay {
            return false;
        }

        let backend = self.fetcher.backend.clone();
        let (disliked, why) = (song.clone(), reason.clone());
        let work = async move { backend.dislike_roamed(disliked, why).await };
        let done = move |core: &mut Self, answer| {
            if let Err(error) = answer {
                core.set_back(SetbackKind::Dislike, error);
            }
            core.skipped(song, listened);
        };
        let telling = self.spawn(work, done);
        self.disliked.push(Disliked {
            song: song_id,
            reason,
            telling,
        });
        self.obey(step, By::User);
        self.plan();
        true
    }

    pub fn undo_dislike(&mut self, song: SongId) -> bool {
        let Some(at) = self.disliked.iter().position(|it| it.song == song) else {
            return false;
        };
        let Disliked {
            reason, telling, ..
        } = self.disliked.remove(at);
        if reason.undoable {
            let backend = self.fetcher.backend.clone();
            let work = async move {
                // The dislike has to be reported before it can be undone.
                telling.await;
                backend.undo_dislike(song, reason).await
            };
            let done = |core: &mut Self, answer| {
                if let Err(error) = answer {
                    core.set_back(SetbackKind::UndoDislike, error);
                }
            };
            self.spawn(work, done).detach();
        } else {
            telling.detach();
        }
        let step = self.queue().undo_dislike(Track::Song(song));
        self.obey(step, By::User);
        self.plan();
        step != Step::Stay
    }

    pub fn picked_song(&self, song: SongId) -> Option<Song> {
        self.picked.get(&song).cloned()
    }

    pub fn start_heartbeat(&mut self, liked: impl IntoIterator<Item = Candidate>) -> bool {
        let knowledge = &self.knowledge;
        let liked = liked.into_iter();
        let liked = liked.map(|song| knowledge.judge(song));
        let queue = Arc::make_mut(&mut self.queue);
        let Some(seed) = queue.start_heartbeat(liked) else {
            return false;
        };
        self.ask_for_heartbeat(seed);
        true
    }

    pub(super) fn ask_for_heartbeat(&mut self, seed: Seed) {
        let backend = self.fetcher.backend.clone();
        let work = async move { backend.heartbeat(seed.song).await };
        self.later(Errand::Heartbeat, work, move |core, answer| {
            let (picks, error) = core.take_in(answer);
            let cleared = core.cleared.as_ref();
            let cleared = cleared.is_some_and(|cleared| core.can_undo(cleared));
            let left = cleared.then(|| core.leaving(ReplacedBy::Heartbeat, false));
            match core.queue().finish_heartbeat(seed, picks) {
                // The tracks can still return to the list the mode started from.
                Heartbeat::Started => core.replaced.extend(left.flatten()),
                Heartbeat::Failed => {
                    core.set_back(SetbackKind::Heartbeat, error.unwrap_or_else(nothing));
                }
                Heartbeat::Outdated => {}
            }
            core.plan();
        });
    }

    /// Stores the song details included in the response.
    fn take_in(&mut self, answer: Result<Picks>) -> (Option<Vec<Pick>>, Option<Error>) {
        let Picks { mut picks, songs } = match answer {
            Ok(picks) => picks,
            Err(error) => return (None, Some(error)),
        };
        for song in songs {
            self.knowledge.learn(Track::Song(song.id), &song);
            self.picked.insert(song.id, song);
        }
        for pick in &mut picks {
            pick.play = self.knowledge.judge((&*pick).into()).play;
        }
        (Some(picks), None)
    }

    fn set_back(&mut self, kind: SetbackKind, error: Error) {
        let number = self.number();
        self.setback = Some(Setback {
            number,
            kind,
            error,
        });
    }
}

fn nothing() -> Error {
    Error::new(ErrorKind::NotFound, "the service returned no songs")
}
