//! How far the episodes of podcasts were heard on this machine. Every page asks
//! here and changes it here, so all of them say the same. The one that plays is
//! a matter of the player and is read from it.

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

/// More than the front page shows, for when some of them are heard meanwhile.
const UNFINISHED: u32 = 8;

/// Where the current episode was seen last. Once there is another track, the
/// player no longer knows.
struct Current {
    episode: EpisodeId,
    podcast: Option<PodcastId>,
    at: Duration,
    length: Option<Duration>,
}

enum Right {
    /// Goes with the account that asked.
    Asking {
        _answer: Task<()>,
    },
    Known(bool),
}

#[derive(Default)]
pub struct Listened {
    /// `None` for one that was never listened to.
    known: HashMap<EpisodeId, Option<EpisodeProgress>>,
    asking: HashSet<EpisodeId>,
    /// The podcasts of which every episode that was listened to is known.
    podcasts: HashSet<PodcastId>,
    asking_podcasts: HashSet<PodcastId>,
    current: Option<Current>,
    /// Those left in the middle, the latest first. `None` until that is known.
    unfinished: Option<Vec<Arc<Episode>>>,
    looking: Option<Task<()>>,
    /// What the service says about episodes that have to be paid for.
    playable: HashMap<EpisodeId, Right>,
}

/// What pages are told.
pub enum Heard {
    /// More may be another way than how far the current episode has come.
    Changed,
    /// The current one has come a little further.
    Further {
        episode: EpisodeId,
        podcast: Option<PodcastId>,
    },
}

impl EventEmitter<Heard> for Listened {}

fn is_begun(progress: &EpisodeProgress) -> bool {
    !progress.finished && progress.position >= EpisodeProgress::BEGUN
}

/// The part that was heard, from 0 to 1.
fn part(progress: &EpisodeProgress) -> f32 {
    progress.position.as_secs_f32() / progress.duration.as_secs_f32().max(1.)
}

/// What stands at the end of a row; nothing for one nobody has begun.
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
    /// Follows what plays, once the services are there.
    pub fn follow(&mut self, cx: &mut Context<Self>) {
        let playback = services(cx).playback.clone();
        cx.observe(&playback, |this, _, cx| this.look(cx)).detach();
        cx.subscribe(&playback, |this, playback, _: &Turned, cx| {
            // What is unfinished is shown from what is kept, also without the
            // network.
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

    /// Sees where the current episode is. The player remembers where the one
    /// before was left, and writes it down.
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
                    // The player knows it only once it has begun.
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

    /// Asks for what is not known yet about these.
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
                    log::warn!("nobody knows how far it was heard: {error}");
                    // It goes on as if nothing was.
                    Vec::new()
                });
                let found: HashMap<_, _> = found.into_iter().map(|it| (it.episode, it)).collect();
                for id in new {
                    this.asking.remove(&id);
                    // What was done meanwhile is newer.
                    if !this.known.contains_key(&id) {
                        this.know(id, found.get(&id).copied(), cx);
                    }
                }
                cx.emit(Heard::Changed);
            });
        })
        .detach();
    }

    /// The same for all episodes of a podcast, also those no list has yet.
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
                    Err(error) => log::warn!("nobody knows what was heard: {error}"),
                }
                // Without an answer it goes on as if nothing was.
                this.podcasts.insert(podcast);
                cx.emit(Heard::Changed);
            });
        })
        .detach();
    }

    /// Those of a podcast that were left in the middle, in any order; `None`
    /// until that is known. Goes through everything that is known.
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

    /// Of the current episode, at this moment.
    fn now(&self, cx: &App) -> Option<EpisodeProgress> {
        let current = self.current.as_ref()?;
        let position = services(cx).engine.player().position();
        progress_of(&Current {
            at: position.at,
            length: position.length.or(current.length),
            ..*current
        })
    }

    /// `None` as well while it is not known.
    pub fn of(&self, id: EpisodeId, cx: &App) -> Option<EpisodeProgress> {
        if self.is_current(id) {
            return self.now(cx);
        }
        self.known.get(&id).copied().flatten()
    }

    pub fn is_finished(&self, id: EpisodeId, cx: &App) -> bool {
        self.of(id, cx).is_some_and(|it| it.finished)
    }

    /// Heard in part, and not to its end.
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

    /// Says of episodes that they were heard to the end, or not at all. The
    /// one that plays goes to its end, and what comes after it begins; it
    /// cannot be one nobody has heard. Gives how they were, for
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

    /// Takes [`Self::set`] back.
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

    /// What was left in the middle, the latest first; `None` until that is
    /// known. Ask for it with [`Self::look_for_unfinished`].
    pub fn unfinished(&self, cx: &App) -> Option<Vec<Arc<Episode>>> {
        let all = self.unfinished.as_ref()?.iter();
        let mut left: Vec<_> = all
            .filter_map(|episode| {
                let progress = self.of(episode.id, cx)?;
                // The current one stays also when it was just taken back to
                // its beginning.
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
                log::warn!("nobody knows what was left in the middle: {error}");
                Vec::new()
            });
            let missing: Vec<_> = (found.iter())
                .filter(|one| one.episode.is_none())
                .map(|one| one.progress.episode)
                .collect();
            let mut asked = Vec::new();
            if !missing.is_empty() {
                // Without the network those are left out.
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
                // What has just begun is not written down yet.
                if let Some(playing) = services(cx).playback.read(cx).episode() {
                    add(playing.clone(), &mut episodes);
                }
                this.unfinished = Some(episodes);
                cx.emit(Heard::Changed);
            });
        }));
    }

    /// Whether the account may hear an episode that has to be paid for. One
    /// that was not asked about is judged by its mark.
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

    /// Asks the service about that.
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
                    log::warn!("nobody knows whether it can be heard: {error}");
                    this.playable.remove(&id);
                }
            });
        });
        (self.playable).insert(id, Right::Asking { _answer: answer });
    }

    /// Somebody else is signed in.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        *self = Self::default();
        self.look(cx);
        self.look_for_unfinished(cx);
        cx.emit(Heard::Changed);
    }
}

/// `None` for one nobody has listened to.
fn write_down(id: EpisodeId, progress: Option<EpisodeProgress>, cx: &App) {
    let profile = services(cx).engine.profile();
    // It is written whether or not anybody waits.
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
    use lapis_model::{Origin, Scene};
    use lapis_player::queue::{Candidate, Source};

    use super::*;
    use crate::made_up;

    #[gpui::test]
    fn what_one_account_may_hear_is_not_left_to_the_next(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let listened = cx.read(|cx| services(cx).listened.clone());
        // It says it is paid for, and the service says that it was.
        let paid = |id| Episode {
            mark: Some(EpisodeMark::Paid),
            ..lapis_fixtures::episode(EpisodeId(id), days::stamp()).expect("it is made up")
        };
        let (first, second) = (paid(10_127), paid(10_126));
        let can = |episode: &Episode, cx: &App| listened.read(cx).can_play(episode, cx);

        listened.update(cx, |listened, cx| {
            listened.want_rights(&first, cx);
            listened.clear(cx);
            listened.want_rights(&second, cx);
        });
        // It was asked about later.
        made_up::until(cx, "an answer", |cx| can(&second, cx));
        assert!(!cx.read(|cx| can(&first, cx)));
    }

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
            // The next one has not heard it, and asks before that is answered.
            drop(services(cx).engine.profile().forget_episode(id));
            crate::services::reload(cx);
            listened.update(cx, |it, cx| it.want([id], cx));
        });
        made_up::until(cx, "an answer", |cx| {
            listened.read(cx).known.contains_key(&id)
        });
        assert_eq!(listened.read_with(cx, |it, cx| it.of(id, cx)), None);
    }

    #[gpui::test]
    fn what_has_just_begun_is_among_the_unfinished(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let id = EpisodeId(10_127);
        let playback = cx.read(|cx| services(cx).playback.clone());
        let source = Source {
            origin: Origin::Other,
            name: "list".into(),
            scene: Scene::Elsewhere,
        };
        let episode = Candidate {
            track: Track::Episode(id),
            play: None,
            podcast: Some(PodcastId(1)),
        };
        playback.update(cx, |it, cx| {
            it.play_list(vec![episode], Some(0), source, cx)
        });
        made_up::until(cx, "the episode", |cx| {
            playback.read(cx).episode().is_some()
        });

        let listened = cx.read(|cx| services(cx).listened.clone());
        listened.update(cx, |it, cx| {
            it.unfinished = None;
            it.look_for_unfinished(cx);
        });
        made_up::until(cx, "what is unfinished", |cx| {
            listened.read(cx).unfinished.is_some()
        });
        let is_there = |it: &Listened| it.unfinished.iter().flatten().any(|one| one.id == id);
        assert!(listened.read_with(cx, |it, _| is_there(it)));
    }
}
