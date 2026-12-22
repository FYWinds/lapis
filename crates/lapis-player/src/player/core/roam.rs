//! Playing what the service chooses: roaming and the heartbeat mode.

use lapis_model::{ArtistId, DislikeAbout, DislikeReason, Pick, Picks, Roamed};

use super::*;
use crate::{player::SetbackKind, queue::Heartbeat};

pub(super) struct Disliked {
    song: SongId,
    reason: DislikeReason,
    telling: Task<()>,
}

impl Core {
    pub fn start_roam(&mut self, like: Vec<SongId>) {
        self.step(|queue| queue.start_roam(like));
        if matches!(self.now, Now::OutOfSongs { failed: Some(_) }) {
            // It gave up on more songs before.
            self.resume();
        }
    }

    /// Gets the first songs before anybody wants to hear them.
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
        // An answer to another question is of no use any more.
        let (like, backend) = (like.to_vec(), self.fetcher.backend.clone());
        self.asked_like.clone_from(&like);
        let work = async move { backend.roam(like).await };
        self.later(Errand::Songs, work, Self::restocked);
    }

    fn restocked(&mut self, answer: Result<Picks>) {
        let (picks, error) = self.take_in(answer);
        let now = self.clock.wall();
        let was_roaming = self.queue.is_roaming();
        let step = self.queue().restock(picks, now);
        match step {
            Step::Restock(_) => self.ask_for_songs(),
            Step::Stop(_) => {
                let error = error.unwrap_or_else(nothing);
                if let Now::OutOfSongs { failed } = &mut self.now {
                    // The failure is that of playing: there is nothing else to
                    // play.
                    *failed = Some(error);
                } else {
                    self.set_back(SetbackKind::Roam, error);
                }
            }
            step => {
                // Roaming, there are songs left, and it asks again at the next.
                if !self.queue.is_roaming() && self.queue.roam().current().is_none() {
                    self.set_back(SetbackKind::Roam, error.unwrap_or_else(nothing));
                }
                // To start roaming is the user's wish, to go on is not.
                let goes_on = was_roaming && self.is_out_of_songs();
                self.obey(step, if goes_on { By::Itself } else { By::User });
            }
        }
        self.plan();
    }

    /// Nothing can play until more songs are there.
    pub(super) fn wait_for_songs(&mut self, by: By) {
        if by == By::User {
            self.end(PlayEnd::Skipped);
            self.paused = false;
        }
        self.close();
        self.from = Duration::ZERO;
        self.set_now(Now::OutOfSongs { failed: None });
    }

    /// The current song, if it is one that roaming came up with.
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
        let listened = self.listened();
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
                log::warn!("the service does not know of a skipped song: {error}");
            }
        };
        self.executor.spawn(work).detach();
    }

    pub fn dislike(&mut self, reason: DislikeReason) -> bool {
        let Some(song) = self.roamed() else {
            return false;
        };
        let song_id = song.song;
        let listened = self.listened();
        let now = self.clock.wall();
        let picked = &self.picked;
        let disliked = match reason.about {
            DislikeAbout::Artist => picked.get(&song.song),
            DislikeAbout::Song => None,
        };
        // Zero is nobody in particular.
        let by = |artist: ArtistId, song: &Song| {
            artist.0 != 0 && song.artists.iter().any(|other| other.id == artist)
        };
        let goes = |track| {
            let Track::Song(other) = track else {
                return false;
            };
            let (Some(disliked), Some(other)) = (disliked, picked.get(&other)) else {
                return false;
            };
            disliked.artists.iter().any(|artist| by(artist.id, other))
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
                // There is nothing to take back before.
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
        let (details, files) = (&self.details, &self.fetcher.files);
        let liked = liked.into_iter();
        let liked = liked.map(|song| judged(details, files, song));
        let queue = Arc::make_mut(&mut self.queue);
        let Some(seed) = queue.start_heartbeat(liked) else {
            return false;
        };
        let backend = self.fetcher.backend.clone();
        let work = async move { backend.heartbeat(seed.song).await };
        self.later(Errand::Heartbeat, work, move |core, answer| {
            let (picks, error) = core.take_in(answer);
            if core.queue().finish_heartbeat(seed, picks) == Heartbeat::Failed {
                core.set_back(SetbackKind::Heartbeat, error.unwrap_or_else(nothing));
            }
            core.plan();
        });
        true
    }

    /// Learns what came along with the songs of an answer.
    fn take_in(&mut self, answer: Result<Picks>) -> (Option<Vec<Pick>>, Option<Error>) {
        let Picks { mut picks, songs } = match answer {
            Ok(picks) => picks,
            Err(error) => return (None, Some(error)),
        };
        for song in songs {
            self.know(Track::Song(song.id), &song);
            self.picked.insert(song.id, song);
        }
        for pick in &mut picks {
            let track = Track::Song(pick.song);
            let detail = self.details.get(&track);
            let play = pick.play.or(detail.map(|detail| detail.play));
            pick.play = playable(&self.fetcher.files, track, play);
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
    Error::new(ErrorKind::NotFound, "the service came up with no songs")
}
