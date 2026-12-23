//! What the catalogue has under a number, filled in as somebody shows it: the
//! songs and the episodes seen since the last sign-in. What was seen before that
//! is on the disk, and the service is only asked for what is not or is old.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, AppContext as _, Context, EntityId, Task};
use lapis_model::{Answer, Backend, Result};
use lapis_store::{Cached, Profile, Reply};

use crate::services::{services, trusts_recent};

/// One of them.
pub trait Item: Clone + Send + Sync + 'static {
    type Id: Copy + Eq + Hash + Send + 'static;

    fn id(&self) -> Self::Id;
    /// The ones that are gone are left out.
    fn ask(backend: &dyn Backend, ids: Vec<Self::Id>) -> Answer<Vec<Self>>;
    /// The ones that are on the disk.
    fn kept(profile: &Profile, ids: Vec<Self::Id>) -> Reply<Vec<Cached<Self>>>;
    fn keep(profile: &Profile, items: Vec<Self>) -> Reply<()>;
    /// For how long the service need not be asked about one that is.
    fn lasts(&self) -> Duration;
    /// Tells others about new ones.
    fn tell(_: &[Arc<Self>], _: &App) {}
}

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

/// What is known about one.
#[derive(Debug)]
pub enum Known<T> {
    Here(Arc<T>),
    /// The catalogue does not have it any more.
    Gone,
    /// The last question about it was not answered.
    Failed,
}

pub struct Stock<T: Item> {
    known: HashMap<T::Id, Known<T>>,
    asked: HashSet<T::Id>,
    /// Of each list on screen, the ones to ask for.
    on_screen: HashMap<EntityId, Vec<T::Id>>,
    /// Wanted by somebody who says so only once: kept until they are known.
    needed: HashSet<T::Id>,
    waiting: Option<Task<()>>,
    /// How many questions in a row were not answered.
    failures: usize,
    again: Task<()>,
    open: usize,
}

impl<T: Item> Stock<T> {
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
        }
    }

    /// With all there is to know.
    pub fn given(items: impl IntoIterator<Item = Arc<T>>) -> Self {
        let mut this = Self::new();
        this.keep(items.into_iter().collect());
        this
    }

    pub fn get(&self, id: T::Id) -> Option<&Known<T>> {
        self.known.get(&id)
    }

    pub fn item(&self, id: T::Id) -> Option<&Arc<T>> {
        match self.known.get(&id)? {
            Known::Here(item) => Some(item),
            Known::Gone | Known::Failed => None,
        }
    }

    /// The ones that came along with something else.
    pub fn add<I>(&mut self, items: I, cx: &mut Context<Self>)
    where
        I: IntoIterator<Item: Into<Arc<T>>>,
    {
        let items: Vec<Arc<T>> = items.into_iter().map(Into::into).collect();
        T::tell(&items, cx);
        self.keep(items);
        cx.notify();
    }

    fn keep(&mut self, items: Vec<Arc<T>>) {
        for item in items {
            self.needed.remove(&item.id());
            self.known.insert(item.id(), Known::Here(item));
        }
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.known.clear();
        self.asked.clear();
        self.on_screen.clear();
        // Answers that were on their way do not count, so what is needed is
        // asked for again.
        self.wait(cx);
        cx.notify();
    }

    /// What a list has on screen now. Call it as often as they are drawn:
    /// only the last call of each list counts. The ones not known yet are asked
    /// for once the list rests, or a few times a second while it moves.
    pub fn want_on_screen(
        &mut self,
        list: EntityId,
        ids: impl Iterator<Item = T::Id>,
        cx: &mut Context<Self>,
    ) {
        self.show(list, ids);
        self.wait(cx);
    }

    /// For somebody who shows them and says so only once. They are not forgotten
    /// until they are known.
    pub fn want(&mut self, ids: impl Iterator<Item = T::Id>, cx: &mut Context<Self>) {
        self.need(ids);
        self.wait(cx);
    }

    fn show(&mut self, list: EntityId, ids: impl Iterator<Item = T::Id>) {
        let missing: Vec<T::Id> = ids.filter(|&id| self.is_missing(id)).collect();
        if missing.is_empty() {
            self.on_screen.remove(&list);
        } else {
            self.on_screen.insert(list, missing);
        }
    }

    fn need(&mut self, ids: impl Iterator<Item = T::Id>) {
        let is_open = |id: &T::Id| matches!(self.known.get(id), None | Some(Known::Failed));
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
    fn next(&mut self) -> Vec<T::Id> {
        let shown = std::mem::take(&mut self.on_screen);
        let shown = shown.into_values().flatten();
        let mut ids: HashSet<T::Id> = shown.chain(self.needed.iter().copied()).collect();
        ids.retain(|&id| self.is_missing(id));
        ids.into_iter().collect()
    }

    /// Asks for what is not on screen: for a list that needs all of its own.
    /// Ones that are known are asked for again if they are old. The question
    /// goes on when the task is dropped.
    pub fn fetch(&mut self, mut ids: Vec<T::Id>, cx: &mut Context<Self>) -> Task<()> {
        ids.retain(|id| !self.asked.contains(id));
        self.request(ids, false, cx)
    }

    pub fn is_asking(&self) -> bool {
        !self.asked.is_empty()
    }

    /// Whether it is neither known nor on its way.
    pub fn is_missing(&self, id: T::Id) -> bool {
        !self.known.contains_key(&id) && !self.asked.contains(&id)
    }

    fn request(&mut self, ids: Vec<T::Id>, on_screen: bool, cx: &mut Context<Self>) -> Task<()> {
        self.asked.extend(&ids);
        let era = services(cx).era();
        // Somebody else may be signed in when the answer is there.
        let profile = services(cx).engine.profile();
        let kept = T::kept(&profile, ids.clone());
        let (done, finished) = async_channel::bounded::<()>(1);
        cx.spawn(async move |this, cx| {
            let kept = kept.await.unwrap_or_else(|error| {
                log::warn!("what is known already cannot be read: {error}");
                Vec::new()
            });
            let asked = this.update(cx, |this, cx| {
                if services(cx).era() != era {
                    return None;
                }
                let ids = this.recall(ids, kept, cx);
                if ids.is_empty() {
                    return None;
                }
                let answer = services(cx).ask(|it| T::ask(&**it, ids.clone()));
                Some((answer, ids))
            });
            if let Ok(Some((answer, ids))) = asked {
                let answer = answer.await;
                let _ = this.update(cx, |this, cx| {
                    if services(cx).era() == era {
                        this.answered(&ids, answer, &profile, cx);
                    }
                });
            }
            let _ = this.update(cx, |this, cx| {
                if on_screen {
                    this.open -= 1;
                }
                this.wait(cx);
            });
            drop(done);
        })
        .detach();
        cx.background_spawn(async move {
            // Never sent anything: it only ends.
            let _ = finished.recv().await;
        })
    }

    /// Takes over what was on the disk. Gives what the service has to be asked
    /// about all the same.
    fn recall(
        &mut self,
        mut ids: Vec<T::Id>,
        kept: Vec<Cached<T>>,
        cx: &mut Context<Self>,
    ) -> Vec<T::Id> {
        let trusts = trusts_recent(cx);
        let is_good = |item: &&Cached<T>| trusts && item.is_within(item.value.lasts());
        let good: HashSet<T::Id> = (kept.iter().filter(is_good))
            .map(|item| item.value.id())
            .collect();
        let new: Vec<Arc<T>> = (kept.into_iter().map(|item| item.value))
            .filter(|item| self.item(item.id()).is_none())
            .map(Arc::new)
            .collect();
        if !new.is_empty() {
            T::tell(&new, cx);
            self.keep(new);
            cx.notify();
        }
        ids.retain(|id| !good.contains(id));
        self.asked.retain(|id| !good.contains(id));
        ids
    }

    fn answered(
        &mut self,
        ids: &[T::Id],
        answer: Result<Vec<T>>,
        profile: &Profile,
        cx: &mut Context<Self>,
    ) {
        if let Ok(items) = &answer {
            // It is written whether or not anybody waits.
            drop(T::keep(profile, items.clone()));
        }
        let answer = answer.map(shared);
        if let Ok(items) = &answer {
            T::tell(items, cx);
        }
        if let Some(after) = self.settle(ids, answer) {
            self.try_later(after, cx);
        }
        cx.notify();
    }

    /// Takes over an answer. Without one it says when to ask again, if anybody
    /// needs one of them.
    fn settle(&mut self, ids: &[T::Id], answer: Result<Vec<Arc<T>>>) -> Option<Duration> {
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

    /// One of them, asked for if need be.
    pub fn load(&mut self, id: T::Id, cx: &mut Context<Self>) -> Task<Option<Arc<T>>> {
        if let Some(item) = self.item(id) {
            return Task::ready(Some(item.clone()));
        }
        let answer = services(cx).ask(|it| T::ask(&**it, vec![id]));
        let era = services(cx).era();
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            this.update(cx, |this, cx| {
                if services(cx).era() != era {
                    return None;
                }
                let items = shared(answer.ok()?);
                T::tell(&items, cx);
                this.settle(&[id], Ok(items));
                cx.notify();
                this.item(id).cloned()
            })
            .ok()?
        })
    }
}

fn shared<T>(items: Vec<T>) -> Vec<Arc<T>> {
    items.into_iter().map(Arc::new).collect()
}

#[cfg(test)]
mod tests {
    use lapis_model::{Error, ErrorKind, Song, SongId};

    use super::*;

    fn list(number: u64) -> EntityId {
        EntityId::from(number)
    }

    fn ids(from: u64, count: usize) -> Vec<SongId> {
        let songs = lapis_fixtures::picks(SongId(from), count as u64).songs;
        songs.iter().map(|song| song.id).collect()
    }

    /// What is asked for now, in order.
    fn asked(songs: &mut Stock<Song>) -> Vec<SongId> {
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
        let mut songs = Stock::<Song>::new();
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
        let mut songs = Stock::<Song>::new();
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
        let answer = shared(lapis_fixtures::picks(SongId(100_000), 1).songs);
        assert_eq!(songs.settle(&now, Ok(answer)), None);
        assert!(songs.item(wanted[0]).is_some());
        assert!(songs.needed.is_empty());
        assert_eq!(asked(&mut songs), []);
    }
}

#[cfg(all(test, feature = "devtools"))]
mod window_tests {
    use gpui::TestAppContext;
    use lapis_fixtures::Scene;
    use lapis_model::{Song, SongId};

    use super::*;
    use crate::made_up::{self, until};

    fn renamed(id: SongId) -> Song {
        let mut song = lapis_fixtures::picks(id, 1).songs.remove(0);
        song.title = "kept".into();
        song
    }

    #[gpui::test]
    fn what_is_on_the_disk_needs_no_network(cx: &mut TestAppContext) {
        let _world = made_up::start_in(Scene::Offline, cx);
        let songs = cx.read(|cx| services(cx).songs.clone());
        let profile = cx.read(|cx| services(cx).engine.profile());
        let kept = renamed(SongId(100_000));
        let (here, other) = (kept.id, SongId(100_001));
        drop(profile.cache_songs(vec![kept]));
        songs
            .update(cx, |songs, cx| songs.fetch(vec![here, other], cx))
            .detach();
        until(cx, "an answer", |cx| songs.read(cx).get(other).is_some());
        songs.read_with(cx, |songs, _| {
            assert!(songs.item(here).is_some());
            assert!(matches!(songs.get(other), Some(Known::Failed)));
        });
    }

    #[gpui::test]
    fn the_service_is_asked_about_what_is_new_or_old(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let songs = cx.read(|cx| services(cx).songs.clone());
        let profile = cx.read(|cx| services(cx).engine.profile());
        let kept = renamed(SongId(100_000));
        let (here, other) = (kept.id, SongId(100_001));
        let title = |songs: &Stock<Song>, id| songs.item(id).map(|song| song.title.clone());
        drop(profile.cache_songs(vec![kept.clone()]));
        songs
            .update(cx, |songs, cx| songs.fetch(vec![here, other], cx))
            .detach();
        until(cx, "the other one", |cx| {
            songs.read(cx).item(other).is_some()
        });
        songs.read_with(cx, |songs, _| {
            assert_eq!(title(songs, here).as_deref(), Some("kept"));
            assert!(songs.asked.is_empty());
        });
        // It is on the disk now, too.
        let both = futures_lite::future::block_on(profile.cached_songs(vec![here, other]));
        assert_eq!(both.expect("the disk works").len(), 2);

        songs.update(cx, |songs, cx| {
            songs.known.clear();
            let old = Cached {
                value: kept,
                saved_at: 0,
            };
            assert_eq!(songs.recall(vec![here], vec![old], cx), [here]);
            assert_eq!(title(songs, here).as_deref(), Some("kept"));
        });
    }
}
