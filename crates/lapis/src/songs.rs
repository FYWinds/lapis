use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use gpui::{AppContext as _, Context, EntityId, Task};
use lapis_model::{Block, Playability, Result, Song, SongId, Track};
use lapis_player::queue::Candidate;

use crate::{network, services::services};

/// Rows on their way across the window are not asked for: only what is still
/// wanted after this long.
const REST: Duration = Duration::from_millis(90);
/// Questions open at the same time.
const AT_ONCE: usize = 3;
/// What somebody needs is asked for again after these times when there was no
/// answer. After that only when the network is back, or the user wants it.
const AGAIN: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(5),
    Duration::from_secs(20),
];

/// What is known about a song.
#[derive(Debug, Clone)]
pub enum Known {
    Song(Arc<Song>),
    /// The catalogue does not have it any more.
    Gone,
    /// The last question about it was not answered.
    Failed,
}

/// Every song seen since the last sign-in, filled in as lists show them.
pub struct Songs {
    known: HashMap<SongId, Known>,
    asked: HashSet<SongId>,
    /// Of each list on screen, the ones to ask for.
    on_screen: HashMap<EntityId, Vec<SongId>>,
    /// Wanted by somebody who says so only once: kept until they are known.
    needed: HashSet<SongId>,
    waiting: Option<Task<()>>,
    /// How many questions in a row were not answered.
    failures: usize,
    again: Task<()>,
    open: usize,
    /// Changes when everything is forgotten; answers from before do not count.
    era: usize,
}

impl Songs {
    pub fn new() -> Self {
        Self {
            known: HashMap::new(),
            asked: HashSet::new(),
            on_screen: HashMap::new(),
            needed: HashSet::new(),
            waiting: None,
            failures: 0,
            again: Task::ready(()),
            open: 0,
            era: 0,
        }
    }

    pub fn get(&self, id: SongId) -> Option<&Known> {
        self.known.get(&id)
    }

    pub fn song(&self, id: SongId) -> Option<&Arc<Song>> {
        match self.known.get(&id)? {
            Known::Song(song) => Some(song),
            Known::Gone | Known::Failed => None,
        }
    }

    /// The song on its way into the queue.
    pub fn candidate(&self, id: SongId) -> Candidate {
        match self.known.get(&id) {
            Some(Known::Song(song)) => Candidate::from(&**song),
            Some(Known::Gone) => Candidate {
                track: Track::Song(id),
                play: Some(Playability::Blocked(Block::NoCopyright)),
                podcast: None,
            },
            Some(Known::Failed) | None => id.into(),
        }
    }

    /// Songs that came along with something else. The player is told, too: it
    /// passes over the ones that turn out not to play.
    pub fn add(&mut self, songs: Vec<Song>, cx: &mut Context<Self>) {
        services(cx).engine.player().learn(&songs);
        self.keep(songs);
        cx.notify();
    }

    fn keep(&mut self, songs: Vec<Song>) {
        for song in songs {
            self.needed.remove(&song.id);
            self.known.insert(song.id, Known::Song(Arc::new(song)));
        }
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.known.clear();
        self.asked.clear();
        self.on_screen.clear();
        self.era += 1;
        // Answers that were on their way do not count, so what is needed is
        // asked for again.
        self.wait(cx);
        cx.notify();
    }

    /// The songs a list has on screen now. Call it as often as they are drawn:
    /// only the last call of each list counts. The ones not known yet are asked
    /// for once the list rests, or a few times a second while it moves.
    pub fn want_on_screen(
        &mut self,
        list: EntityId,
        ids: impl Iterator<Item = SongId>,
        cx: &mut Context<Self>,
    ) {
        self.show(list, ids);
        self.wait(cx);
    }

    /// Songs that somebody shows who says so only once. They are not forgotten
    /// until they are known.
    pub fn want(&mut self, ids: impl Iterator<Item = SongId>, cx: &mut Context<Self>) {
        self.need(ids);
        self.wait(cx);
    }

    fn show(&mut self, list: EntityId, ids: impl Iterator<Item = SongId>) {
        let missing: Vec<SongId> = ids.filter(|&id| self.is_missing(id)).collect();
        if missing.is_empty() {
            self.on_screen.remove(&list);
        } else {
            self.on_screen.insert(list, missing);
        }
    }

    fn need(&mut self, ids: impl Iterator<Item = SongId>) {
        let is_open = |id: &SongId| matches!(self.known.get(id), None | Some(Known::Failed));
        self.needed.extend(ids.filter(is_open));
    }

    /// Asks again for what could not be had.
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        self.known
            .retain(|_, known| !matches!(known, Known::Failed));
        self.failures = 0;
        self.wait(cx);
        cx.notify();
    }

    fn wait(&mut self, cx: &mut Context<Self>) {
        let is_wanted =
            !self.on_screen.is_empty() || self.needed.iter().any(|&id| self.is_missing(id));
        if !is_wanted || self.waiting.is_some() || self.open >= AT_ONCE {
            return;
        }
        self.waiting = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REST).await;
            let _ = this.update(cx, |this, cx| {
                this.waiting = None;
                this.ask(cx);
            });
        }));
    }

    fn ask(&mut self, cx: &mut Context<Self>) {
        let ids = self.next();
        if !ids.is_empty() {
            self.open += 1;
            self.request(ids, true, cx).detach();
        }
    }

    /// What to ask for now.
    fn next(&mut self) -> Vec<SongId> {
        let shown = std::mem::take(&mut self.on_screen);
        let shown = shown.into_values().flatten();
        let mut ids: HashSet<SongId> = shown.chain(self.needed.iter().copied()).collect();
        ids.retain(|&id| self.is_missing(id));
        ids.into_iter().collect()
    }

    /// Asks for songs that are not on screen: for a list that needs all of its
    /// own. The question goes on when the task is dropped.
    pub fn fetch(&mut self, ids: Vec<SongId>, cx: &mut Context<Self>) -> Task<()> {
        self.request(ids, false, cx)
    }

    /// Whether it is neither known nor on its way.
    pub fn is_missing(&self, id: SongId) -> bool {
        !self.known.contains_key(&id) && !self.asked.contains(&id)
    }

    fn request(&mut self, ids: Vec<SongId>, on_screen: bool, cx: &mut Context<Self>) -> Task<()> {
        self.asked.extend(&ids);
        let answer = services(cx).backend().songs(ids.clone());
        let era = self.era;
        let (done, finished) = async_channel::bounded::<()>(1);
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                if on_screen {
                    this.open -= 1;
                }
                if this.era != era {
                    return;
                }
                network::heard(&answer, cx);
                if let Ok(songs) = &answer {
                    services(cx).engine.player().learn(songs);
                }
                if let Some(after) = this.settle(&ids, answer) {
                    this.try_later(after, cx);
                }
                this.wait(cx);
                cx.notify();
            });
            drop(done);
        })
        .detach();
        cx.background_spawn(async move {
            // Never sent anything: it only ends.
            let _ = finished.recv().await;
        })
    }

    /// Takes over an answer. Without one it says when to ask again, if anybody
    /// needs one of the songs.
    fn settle(&mut self, ids: &[SongId], answer: Result<Vec<Song>>) -> Option<Duration> {
        let is_answered = answer.is_ok();
        self.keep(answer.unwrap_or_default());
        for id in ids {
            self.asked.remove(id);
            let rest = if is_answered {
                self.needed.remove(id);
                Known::Gone
            } else {
                Known::Failed
            };
            self.known.entry(*id).or_insert(rest);
        }
        if is_answered {
            self.failures = 0;
            return None;
        }
        let after = AGAIN.get(self.failures).copied();
        self.failures += 1;
        after.filter(|_| ids.iter().any(|id| self.needed.contains(id)))
    }

    fn try_later(&mut self, after: Duration, cx: &mut Context<Self>) {
        self.again = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(after).await;
            let _ = this.update(cx, |this, cx| {
                this.forgive_needed();
                this.wait(cx);
            });
        });
    }

    fn forgive_needed(&mut self) {
        let needed = &self.needed;
        self.known
            .retain(|id, known| !matches!(known, Known::Failed) || !needed.contains(id));
    }

    /// One song, asked for if need be.
    pub fn load(&mut self, id: SongId, cx: &mut Context<Self>) -> Task<Option<Arc<Song>>> {
        if let Some(song) = self.song(id) {
            return Task::ready(Some(song.clone()));
        }
        let answer = services(cx).backend().songs(vec![id]);
        let era = self.era;
        cx.spawn(async move |this, cx| {
            let song = answer.await.ok()?.into_iter().next()?;
            this.update(cx, |this, cx| {
                if this.era == era {
                    this.add(vec![song], cx);
                }
                this.song(id).cloned()
            })
            .ok()?
        })
    }
}

#[cfg(test)]
mod tests {
    use lapis_model::{Error, ErrorKind};

    use super::*;
    use crate::fixtures;

    fn list(number: u64) -> EntityId {
        EntityId::from(number)
    }

    fn ids(from: u64, count: usize) -> Vec<SongId> {
        let songs = fixtures::picks(SongId(from), count as u64).songs;
        songs.iter().map(|song| song.id).collect()
    }

    /// What is asked for now, in order.
    fn asked(songs: &mut Songs) -> Vec<SongId> {
        let mut ids = songs.next();
        songs.asked.extend(&ids);
        ids.sort_by_key(|id| id.0);
        ids
    }

    fn unanswered<T>() -> Result<T> {
        Err(Error::new(ErrorKind::Server, "made up"))
    }

    #[test]
    fn nobody_forgets_what_another_wants() {
        let wanted = ids(100_000, 6);
        let mut songs = Songs::new();
        songs.need(wanted[0..1].iter().copied());
        songs.need(wanted[1..2].iter().copied());
        songs.need(std::iter::empty());
        songs.show(list(1), wanted[2..4].iter().copied());
        songs.show(list(2), wanted[4..6].iter().copied());
        // This one was scrolled since.
        songs.show(list(1), wanted[3..4].iter().copied());
        let mut all = [&wanted[0..2], &wanted[3..6]].concat();
        all.sort_by_key(|id| id.0);
        assert_eq!(asked(&mut songs), all);
        assert_eq!(asked(&mut songs), []);
    }

    #[test]
    fn what_is_needed_is_asked_for_until_there_is_an_answer() {
        let wanted = ids(100_000, 2);
        let mut songs = Songs::new();
        songs.need(wanted[0..1].iter().copied());
        songs.show(list(1), wanted[1..2].iter().copied());
        for after in AGAIN {
            let now = asked(&mut songs);
            assert!(now.contains(&wanted[0]));
            assert_eq!(songs.settle(&now, unanswered()), Some(after));
            assert_eq!(asked(&mut songs), []);
            songs.forgive_needed();
            // Rows say themselves that they failed.
            assert!(matches!(songs.get(wanted[1]), Some(Known::Failed)));
        }
        let now = asked(&mut songs);
        assert_eq!(now, wanted[0..1]);
        assert_eq!(songs.settle(&now, unanswered()), None);

        songs.forgive_needed();
        let now = asked(&mut songs);
        let answer = fixtures::picks(SongId(100_000), 1).songs;
        assert_eq!(songs.settle(&now, Ok(answer)), None);
        assert!(songs.song(wanted[0]).is_some());
        assert!(songs.needed.is_empty());
        assert_eq!(asked(&mut songs), []);
    }
}
