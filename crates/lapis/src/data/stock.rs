//! Catalog items by id, loaded as they are shown: the songs and episodes seen
//! since the last sign-in. Items seen earlier are on disk, and the service is
//! only asked for those that are missing there or outdated.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, AppContext as _, Context, EntityId, Task};
use lapis_model::{Answer, Backend, Result};
use lapis_store::{Cached, Profile, Reply};

use crate::services::{services, trusts_recent};

/// A kind of catalog item.
pub trait Item: Clone + Send + Sync + 'static {
    type Id: Copy + Eq + Hash + Send + 'static;

    fn id(&self) -> Self::Id;
    /// Requests items. Those that no longer exist are left out of the answer.
    fn ask(backend: &dyn Backend, ids: Vec<Self::Id>) -> Answer<Vec<Self>>;
    /// Reads the items that are on disk.
    fn kept(profile: &Profile, ids: Vec<Self::Id>) -> Reply<Vec<Cached<Self>>>;
    fn keep(profile: &Profile, items: Vec<Self>) -> Reply<()>;
    /// How long the item can be used before the service is asked again.
    fn lasts(&self) -> Duration;
    /// Passes new items on to other components.
    fn tell(_: &[Arc<Self>], _: &App) {}
    /// Called with every answer of the service. `profile` belongs to the account
    /// that asked for `ids`.
    fn answered(_ids: &[Self::Id], _items: &[Arc<Self>], _profile: &Profile, _: &mut App) {}
}

/// Items that are only scrolled past are not requested: they must still be
/// wanted after this delay.
const REST: Duration = Duration::from_millis(90);
/// Maximum number of parallel requests.
const AT_ONCE: usize = 3;
/// Delays before needed items are requested again after a failure. After the
/// last one, only a restored connection or the user triggers another request.
const AGAIN: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(5),
    Duration::from_secs(20),
];

/// What is known about an item.
#[derive(Debug)]
pub enum Known<T> {
    Here(Arc<T>),
    /// The item is no longer in the catalog.
    Gone,
    /// The last request for it failed.
    Failed,
}

pub struct Stock<T: Item> {
    known: HashMap<T::Id, Known<T>>,
    asked: HashSet<T::Id>,
    /// The items to request for each list on screen.
    on_screen: HashMap<EntityId, Vec<T::Id>>,
    /// Items from callers that ask only once: kept until they are known.
    needed: HashSet<T::Id>,
    waiting: Option<Task<()>>,
    /// Number of consecutive failed requests.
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

    /// A stock that already has all of its items.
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

    /// Adds items that came with another answer.
    pub fn add<I>(&mut self, items: I, cx: &mut Context<Self>)
    where
        I: IntoIterator<Item: Into<Arc<T>>>,
    {
        let items: Vec<Arc<T>> = items.into_iter().map(Into::into).collect();
        T::tell(&items, cx);
        self.keep(items);
        cx.notify();
    }

    /// Updates the items that are already loaded, and ignores the others.
    pub fn renew(&mut self, items: &[Arc<T>], cx: &mut Context<Self>) {
        let known = items.iter().filter(|item| self.item(item.id()).is_some());
        let known: Vec<_> = known.cloned().collect();
        if !known.is_empty() {
            self.add(known, cx);
        }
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
        // Pending answers are discarded, so needed items have to be requested
        // again.
        self.wait(cx);
        cx.notify();
    }

    /// Sets what a list currently has on screen. Call it on every draw: only the
    /// last call of each list counts. Missing items are requested once the list
    /// stops moving, or a few times a second while it moves.
    pub fn want_on_screen(
        &mut self,
        list: EntityId,
        ids: impl Iterator<Item = T::Id>,
        cx: &mut Context<Self>,
    ) {
        self.show(list, ids);
        self.wait(cx);
    }

    /// For callers that show the items but ask only once. The items are
    /// remembered until they are known.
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

    /// Retries the items that failed to load.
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

    /// The items to request now.
    fn next(&mut self) -> Vec<T::Id> {
        let shown = std::mem::take(&mut self.on_screen);
        let shown = shown.into_values().flatten();
        let mut ids: HashSet<T::Id> = shown.chain(self.needed.iter().copied()).collect();
        ids.retain(|&id| self.is_missing(id));
        ids.into_iter().collect()
    }

    /// Requests items that are not on screen, for a list that needs all of its
    /// items. Known ones are requested again if they are outdated. The request
    /// continues when the task is dropped.
    pub fn fetch(&mut self, mut ids: Vec<T::Id>, cx: &mut Context<Self>) -> Task<()> {
        ids.retain(|id| !self.asked.contains(id));
        self.request(ids, false, cx)
    }

    pub fn is_asking(&self) -> bool {
        !self.asked.is_empty()
    }

    /// Whether the item is neither known nor being requested.
    pub fn is_missing(&self, id: T::Id) -> bool {
        !self.known.contains_key(&id) && !self.asked.contains(&id)
    }

    fn request(&mut self, ids: Vec<T::Id>, on_screen: bool, cx: &mut Context<Self>) -> Task<()> {
        self.asked.extend(&ids);
        let era = services(cx).era();
        // Another account may be signed in by the time the answer arrives.
        let profile = services(cx).engine.profile();
        let kept = T::kept(&profile, ids.clone());
        let (done, finished) = async_channel::bounded::<()>(1);
        cx.spawn(async move |this, cx| {
            let kept = kept.await.unwrap_or_else(|error| {
                log::warn!("failed to read cached items: {error}");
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
            // Nothing is ever sent; this returns once the channel is closed.
            let _ = finished.recv().await;
        })
    }

    /// Adds the items that were on disk. Returns the ones that still have to be
    /// requested from the service.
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
            // The write completes even if the reply is dropped.
            drop(T::keep(profile, items.clone()));
        }
        let answer = answer.map(shared);
        if let Ok(items) = &answer {
            T::tell(items, cx);
            T::answered(ids, items, profile, cx);
        }
        if let Some(after) = self.settle(ids, answer) {
            self.try_later(after, cx);
        }
        cx.notify();
    }

    /// Applies an answer. After a failure, returns when to ask again if any of
    /// the items is needed.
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

    /// Returns an item, requesting it if necessary.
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

    /// The items to request now, in order.
    fn asked(songs: &mut Stock<Song>) -> Vec<SongId> {
        let mut ids = songs.next();
        songs.asked.extend(&ids);
        ids.sort_by_key(|id| id.0);
        ids
    }

    #[test]
    fn nobody_forgets_what_another_wants() {
        let ids = |range: std::ops::Range<u64>| range.map(SongId);
        let list = |number: u64| EntityId::from(number);
        let mut songs = Stock::<Song>::new();
        songs.need(ids(0..1));
        songs.need(ids(1..2));
        songs.need(ids(0..0));
        songs.show(list(1), ids(2..4));
        songs.show(list(2), ids(4..6));
        // This list was scrolled in the meantime.
        songs.show(list(1), ids(3..4));
        assert_eq!(asked(&mut songs), [0, 1, 3, 4, 5].map(SongId));
        assert_eq!(asked(&mut songs), []);
    }

    #[test]
    fn what_is_needed_is_asked_for_until_there_is_an_answer() {
        let needed = SongId(1);
        let mut songs = Stock::<Song>::new();
        songs.need(std::iter::once(needed));
        for again in [true, true, true, false] {
            assert_eq!(asked(&mut songs), [needed]);
            let failure = Err(Error::new(ErrorKind::Server, "made up"));
            assert_eq!(songs.settle(&[needed], failure).is_some(), again);
            assert!(matches!(songs.get(needed), Some(Known::Failed)));
            assert_eq!(asked(&mut songs), []);
            songs.forgive_needed();
        }
        assert_eq!(asked(&mut songs), [needed]);
        songs.settle(&[needed], Ok(Vec::new()));
        songs.forgive_needed();
        assert_eq!(asked(&mut songs), []);
    }
}

#[cfg(all(test, feature = "devtools"))]
mod window_tests {
    use gpui::TestAppContext;
    use lapis_model::{Song, SongId};

    use super::*;
    use crate::made_up::{self, until};

    #[gpui::test]
    fn the_service_is_asked_about_what_is_new_or_old(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let songs = cx.read(|cx| services(cx).songs.clone());
        let profile = cx.read(|cx| services(cx).engine.profile());
        let mut kept = lapis_fixtures::picks(SongId(100_000), 1).songs.remove(0);
        kept.title = "kept".into();
        let (here, other) = (kept.id, SongId(100_001));
        let is_kept = |songs: &Stock<Song>| songs.item(here).is_some_and(|it| &*it.title == "kept");
        drop(profile.cache_songs(vec![kept.clone()]));
        songs
            .update(cx, |songs, cx| songs.fetch(vec![here, other], cx))
            .detach();
        until(cx, "the other one", |cx| {
            songs.read(cx).item(other).is_some()
        });
        assert!(songs.read_with(cx, |songs, _| is_kept(songs)));
        // The other one is on disk now, too.
        let both = futures_lite::future::block_on(profile.cached_songs(vec![here, other]));
        assert_eq!(both.expect("the store should be readable").len(), 2);

        songs.update(cx, |songs, cx| {
            songs.known.clear();
            let old = Cached {
                value: kept,
                saved_at: 0,
            };
            assert_eq!(songs.recall(vec![here], vec![old], cx), [here]);
            assert!(is_kept(songs));
        });
    }
}
