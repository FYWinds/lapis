//! Listening progress of podcast episodes on this machine. All pages read and
//! change it here, so that they stay consistent. The progress of the current
//! episode is read from the player.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, Context, EventEmitter, Task};
use lapis_model::{Episode, EpisodeId, EpisodeMark, Membership, PodcastId, Track};
use lapis_store::EpisodeProgress;
use lapis_ui::{HeardMark, format};

use crate::data::days;
use crate::playing::playback::Turned;
use crate::services::services;
use crate::text::data as text;

/// More than the home page shows, in case some are finished in the meantime.
const UNFINISHED: u32 = 8;

/// The last known position of the current episode. The player no longer knows
/// it once the track has changed.
struct Current {
    episode: EpisodeId,
    podcast: Option<PodcastId>,
    at: Duration,
    length: Option<Duration>,
}

enum Right {
    /// Dropped when the account changes, which cancels the request.
    Asking {
        _answer: Task<()>,
    },
    Known(bool),
}

#[derive(Default)]
pub struct Listened {
    /// `None` for an episode that was never played.
    known: HashMap<EpisodeId, Option<EpisodeProgress>>,
    asking: HashSet<EpisodeId>,
    /// The podcasts for which the progress of all played episodes is known.
    podcasts: HashSet<PodcastId>,
    asking_podcasts: HashSet<PodcastId>,
    current: Option<Current>,
    /// Partly played episodes, latest first. `None` until they are loaded.
    unfinished: Option<Vec<Arc<Episode>>>,
    looking: Option<Task<()>>,
    /// Whether the service lets the account play episodes that cost money.
    playable: HashMap<EpisodeId, Right>,
}

/// Events for the pages.
pub enum Heard {
    /// Anything may have changed, not only the position of the current episode.
    Changed,
    /// Only the position of the current episode has advanced.
    Further {
        episode: EpisodeId,
        podcast: Option<PodcastId>,
    },
}

impl EventEmitter<Heard> for Listened {}

fn is_begun(progress: &EpisodeProgress) -> bool {
    !progress.finished && progress.position >= EpisodeProgress::BEGUN
}

/// The part that was played, from 0 to 1.
fn part(progress: &EpisodeProgress) -> f32 {
    progress.position.as_secs_f32() / progress.duration.as_secs_f32().max(1.)
}

/// The mark at the end of a row; `None` for an episode that was not started.
fn mark(progress: &EpisodeProgress) -> Option<HeardMark> {
    if progress.finished {
        return Some(HeardMark::finished());
    }
    is_begun(progress).then(|| {
        let rest = progress.duration.saturating_sub(progress.position);
        let rest = rest.max(Duration::from_secs(60));
        HeardMark::partly(part(progress), text::time_left(format::length(rest)))
    })
}

fn add(episode: Arc<Episode>, to: &mut Vec<Arc<Episode>>) {
    if to.iter().all(|known| known.id != episode.id) {
        to.push(episode);
    }
}

impl Listened {
    /// Observes the playback. Call this once the services are installed.
    pub fn follow(&mut self, cx: &mut Context<Self>) {
        let playback = services(cx).playback.clone();
        cx.observe(&playback, |this, _, cx| this.look(cx)).detach();
        cx.subscribe(&playback, |this, playback, _: &Turned, cx| {
            // Unfinished episodes are shown from the cache, so that they are
            // also available offline.
            let Some(episode) = playback.read(cx).episode().cloned() else {
                return;
            };
            let profile = services(cx).engine.profile();
            drop(profile.cache_episodes(vec![(*episode).clone()]));
            if let Some(unfinished) = &mut this.unfinished {
                add(episode, unfinished);
            }
        })
        .detach();
        self.look(cx);
    }

    /// Updates the position of the current episode. The player itself remembers
    /// and saves where the previous one was stopped.
    fn look(&mut self, cx: &mut Context<Self>) {
        let playback = services(cx).playback.read(cx);
        let queue = &playback.snapshot().queue;
        let playing = queue.current().and_then(|entry| match entry.track {
            Track::Episode(id) => {
                let known = playback.episode().filter(|episode| episode.id == id);
                let position = playback.position(cx);
                Some(Current {
                    episode: id,
                    podcast: entry.podcast.or(known.map(|episode| episode.podcast.id)),
                    at: position.at,
                    // The player knows it only once playback has started.
                    length: (position.length.or(known.map(|episode| episode.duration)))
                        .filter(|length| !length.is_zero()),
                })
            }
            _ => None,
        });
        let before = std::mem::replace(&mut self.current, playing);
        let what = |current: &Option<Current>| {
            let current = current.as_ref();
            current.map(|it| (it.episode, it.podcast.is_some() && it.length.is_some()))
        };
        let is_other = what(&before) != what(&self.current);
        let before = before.filter(|before| !self.is_current(before.episode));
        if let Some(before) = &before {
            let progress = progress_of(before).filter(|it| it.finished || is_begun(it));
            if let Some(progress) = progress {
                self.known.insert(before.episode, Some(progress));
            }
            self.look_for_unfinished(cx);
        }
        match &self.current {
            _ if is_other => cx.emit(Heard::Changed),
            Some(current) => cx.emit(Heard::Further {
                episode: current.episode,
                podcast: current.podcast,
            }),
            None => {}
        }
    }

    fn know(&mut self, id: EpisodeId, progress: Option<EpisodeProgress>, cx: &App) {
        let start = progress.filter(is_begun).map(|it| it.resume_at());
        self.known.insert(id, progress);
        if self.current.as_ref().is_none_or(|it| it.episode != id) {
            let player = services(cx).engine.player();
            player.set_start(Track::Episode(id), start);
        }
    }

    /// Loads the progress of these episodes if it is not known yet.
    pub fn want(&mut self, ids: impl IntoIterator<Item = EpisodeId>, cx: &mut Context<Self>) {
        let new: Vec<_> = ids
            .into_iter()
            .filter(|id| !self.known.contains_key(id) && self.asking.insert(*id))
            .collect();
        if new.is_empty() {
            return;
        }
        let found = services(cx).engine.profile().episodes(new.clone());
        let era = services(cx).era();
        cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                if services(cx).era() != era {
                    return;
                }
                let found = found.unwrap_or_else(|error| {
                    log::warn!("failed to read the listening progress: {error}");
                    // Continue as if none of them had been played.
                    Vec::new()
                });
                let found: HashMap<_, _> = found.into_iter().map(|it| (it.episode, it)).collect();
                for id in new {
                    this.asking.remove(&id);
                    // Anything set in the meantime is newer.
                    if !this.known.contains_key(&id) {
                        this.know(id, found.get(&id).copied(), cx);
                    }
                }
                cx.emit(Heard::Changed);
            });
        })
        .detach();
    }

    /// Like [`Self::want`], for all episodes of a podcast, including those that
    /// are not in a list yet.
    pub fn want_podcast(&mut self, podcast: PodcastId, cx: &mut Context<Self>) {
        if self.podcasts.contains(&podcast) || !self.asking_podcasts.insert(podcast) {
            return;
        }
        let found = services(cx).engine.profile().episodes_of(podcast);
        let era = services(cx).era();
        cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                if services(cx).era() != era {
                    return;
                }
                this.asking_podcasts.remove(&podcast);
                match found {
                    Ok(found) => {
                        for progress in found {
                            if !this.known.contains_key(&progress.episode) {
                                this.know(progress.episode, Some(progress), cx);
                            }
                        }
                    }
                    Err(error) => log::warn!("failed to read a podcast's progress: {error}"),
                }
                // On failure, continue as if none had been played.
                this.podcasts.insert(podcast);
                cx.emit(Heard::Changed);
            });
        })
        .detach();
    }

    /// The partly played episodes of a podcast, in any order; `None` until that
    /// is known. Iterates over all known progress.
    pub fn begun_of(&self, podcast: PodcastId, cx: &App) -> Option<Vec<EpisodeProgress>> {
        if !self.podcasts.contains(&podcast) {
            return None;
        }
        let known = (self.known.values().flatten().copied())
            .filter(|progress| !self.is_current(progress.episode))
            .chain(self.now(cx));
        let begun = known.filter(|progress| progress.podcast == podcast && is_begun(progress));
        Some(begun.collect())
    }

    pub fn is_current(&self, id: EpisodeId) -> bool {
        self.current.as_ref().is_some_and(|it| it.episode == id)
    }

    /// The progress of the current episode at this moment.
    fn now(&self, cx: &App) -> Option<EpisodeProgress> {
        let current = self.current.as_ref()?;
        let position = services(cx).engine.player().position();
        progress_of(&Current {
            at: position.at,
            length: position.length.or(current.length),
            ..*current
        })
    }

    /// Also `None` while the progress is not known yet.
    pub fn of(&self, id: EpisodeId, cx: &App) -> Option<EpisodeProgress> {
        if self.is_current(id) {
            return self.now(cx);
        }
        self.known.get(&id).copied().flatten()
    }

    pub fn is_finished(&self, id: EpisodeId, cx: &App) -> bool {
        self.of(id, cx).is_some_and(|it| it.finished)
    }

    /// Whether the episode was started but not finished.
    pub fn is_begun(&self, id: EpisodeId, cx: &App) -> bool {
        self.of(id, cx).as_ref().is_some_and(is_begun)
    }

    pub fn mark(&self, id: EpisodeId, cx: &App) -> Option<HeardMark> {
        let lit = self.is_current(id);
        self.of(id, cx)
            .as_ref()
            .and_then(mark)
            .map(|it| it.lit(lit))
    }

    /// Marks episodes as finished or as not played. For the current episode,
    /// marking it as finished seeks to its end, so that the next track starts;
    /// it cannot be marked as not played. Returns the previous progress for
    /// [`Self::restore`].
    pub fn set(
        &mut self,
        episodes: &[Arc<Episode>],
        finished: bool,
        cx: &mut Context<Self>,
    ) -> Vec<(EpisodeId, Option<EpisodeProgress>)> {
        let mut before = Vec::with_capacity(episodes.len());
        for episode in episodes {
            if self.is_current(episode.id) {
                if let Some(was) = self.now(cx).filter(|was| finished && !was.finished) {
                    before.push((episode.id, Some(was)));
                    services(cx).engine.player().seek(was.duration);
                }
                continue;
            }
            let was = self.known.get(&episode.id).copied().flatten();
            before.push((episode.id, was));
            let now = finished.then(|| match was {
                Some(was) => EpisodeProgress {
                    finished: true,
                    ..was
                },
                None => EpisodeProgress {
                    episode: episode.id,
                    podcast: episode.podcast.id,
                    position: Duration::ZERO,
                    duration: episode.duration,
                    finished: true,
                    at: days::stamp(),
                },
            });
            write_down(episode.id, now, cx);
            self.know(episode.id, now, cx);
        }
        self.look_for_unfinished(cx);
        cx.emit(Heard::Changed);
        before
    }

    /// Undoes [`Self::set`].
    pub fn restore(
        &mut self,
        before: Vec<(EpisodeId, Option<EpisodeProgress>)>,
        cx: &mut Context<Self>,
    ) {
        for (id, was) in before {
            if self.is_current(id) {
                if let Some(was) = was {
                    services(cx).engine.player().seek(was.position);
                }
                continue;
            }
            write_down(id, was, cx);
            self.know(id, was, cx);
        }
        self.look_for_unfinished(cx);
        cx.emit(Heard::Changed);
    }

    /// Partly played episodes, latest first; `None` until they are loaded. Load
    /// them with [`Self::look_for_unfinished`].
    pub fn unfinished(&self, cx: &App) -> Option<Vec<Arc<Episode>>> {
        let all = self.unfinished.as_ref()?.iter();
        let mut left: Vec<_> = all
            .filter_map(|episode| {
                let progress = self.of(episode.id, cx)?;
                // The current one also stays when it was just rewound to the
                // beginning.
                let was_begun = || {
                    (self.known.get(&episode.id))
                        .is_some_and(|it| it.as_ref().is_some_and(is_begun))
                };
                let stays = is_begun(&progress) || !progress.finished && was_begun();
                stays.then(|| (progress.at, episode.clone()))
            })
            .collect();
        left.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
        Some(left.into_iter().map(|(_, episode)| episode).collect())
    }

    pub fn look_for_unfinished(&mut self, cx: &mut Context<Self>) {
        let profile = services(cx).engine.profile();
        self.looking = Some(cx.spawn(async move |this, cx| {
            let found = profile.unfinished_episodes(UNFINISHED).await;
            let found = found.unwrap_or_else(|error| {
                log::warn!("failed to read the unfinished episodes: {error}");
                Vec::new()
            });
            let missing: Vec<_> = (found.iter())
                .filter(|one| one.episode.is_none())
                .map(|one| one.progress.episode)
                .collect();
            let mut asked = Vec::new();
            if !missing.is_empty() {
                // Without a network connection those are left out.
                let answer = cx.update(|cx| services(cx).ask(|it| it.episodes(missing)));
                asked = answer.await.unwrap_or_default();
                drop(profile.cache_episodes(asked.clone()));
            }
            let _ = this.update(cx, |this, cx| {
                let mut episodes = Vec::new();
                for one in found {
                    let id = one.progress.episode;
                    if !this.known.contains_key(&id) {
                        this.know(id, Some(one.progress), cx);
                    }
                    let given = one.episode;
                    let given =
                        given.or_else(|| asked.iter().find(|episode| episode.id == id).cloned());
                    episodes.extend(given.map(Arc::new));
                }
                // An episode that has just been started is not saved yet.
                if let Some(playing) = services(cx).playback.read(cx).episode() {
                    add(playing.clone(), &mut episodes);
                }
                this.unfinished = Some(episodes);
                cx.emit(Heard::Changed);
            });
        }));
    }

    /// Whether the account may play an episode that costs money. Until the
    /// service has answered, this is decided by the mark of the episode.
    pub fn can_play(&self, episode: &Episode, cx: &App) -> bool {
        let by_mark = match episode.mark {
            Some(EpisodeMark::Paid) => false,
            Some(EpisodeMark::Members) => {
                let user = services(cx).library.read(cx).user();
                user.is_some_and(|account| account.membership != Membership::None)
            }
            Some(EpisodeMark::Bought | EpisodeMark::LimitedFree) | None => return true,
        };
        match self.playable.get(&episode.id) {
            Some(Right::Known(can)) => *can,
            Some(Right::Asking { .. }) | None => by_mark,
        }
    }

    /// Asks the service whether the account may play the episode.
    pub fn want_rights(&mut self, episode: &Episode, cx: &mut Context<Self>) {
        let is_question = matches!(episode.mark, Some(EpisodeMark::Paid | EpisodeMark::Members));
        let id = episode.id;
        if !is_question || self.playable.contains_key(&id) {
            return;
        }
        let answer = services(cx).ask(|it| it.can_play_episode(id));
        let answer = cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| match answer {
                Ok(can) => {
                    this.playable.insert(id, Right::Known(can));
                    cx.emit(Heard::Changed);
                }
                Err(error) => {
                    log::warn!("failed to check whether an episode is playable: {error}");
                    this.playable.remove(&id);
                }
            });
        });
        (self.playable).insert(id, Right::Asking { _answer: answer });
    }

    /// Called when the account changes.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        *self = Self::default();
        self.look(cx);
        self.look_for_unfinished(cx);
        cx.emit(Heard::Changed);
    }
}

/// `None` deletes the progress of the episode.
fn write_down(id: EpisodeId, progress: Option<EpisodeProgress>, cx: &App) {
    let profile = services(cx).engine.profile();
    // The write completes even if the reply is dropped.
    drop(match progress {
        Some(progress) => profile.restore_episode(progress),
        None => profile.forget_episode(id),
    });
}

fn progress_of(current: &Current) -> Option<EpisodeProgress> {
    let duration = current.length?;
    Some(EpisodeProgress {
        episode: current.episode,
        podcast: current.podcast?,
        position: current.at,
        duration,
        finished: current.at + EpisodeProgress::REST > duration,
        at: days::stamp(),
    })
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::made_up;

    #[gpui::test]
    fn what_one_account_has_heard_is_nothing_to_the_next(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let id = EpisodeId(10_127);
        let heard = EpisodeProgress {
            episode: id,
            podcast: PodcastId(1),
            position: Duration::from_secs(60),
            duration: Duration::from_secs(600),
            finished: false,
            at: 1,
        };
        let listened = cx.read(|cx| services(cx).listened.clone());
        cx.update(|cx| {
            drop(services(cx).engine.profile().restore_episode(heard));
            listened.update(cx, |it, cx| it.want([id], cx));
            // The next account has not played it, and asks before the first
            // request is answered.
            drop(services(cx).engine.profile().forget_episode(id));
            crate::services::reload(cx);
            listened.update(cx, |it, cx| it.want([id], cx));
        });
        made_up::until(cx, "an answer", |cx| {
            listened.read(cx).known.contains_key(&id)
        });
        assert_eq!(listened.read_with(cx, |it, cx| it.of(id, cx)), None);
    }
}
