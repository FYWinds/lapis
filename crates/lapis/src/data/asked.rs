//! A single request of a page to the service, for a section, a tile or a list.
//! Each is sent on its own, shows the cached answer until the new one arrives,
//! and can fail and be retried independently of the others.

use std::future::pending;
use std::pin::{Pin, pin};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_lite::future::or;
use gpui::{Context, EventEmitter, Task};
use lapis_model::{Answer, Backend, Error, ErrorKind, Load, Playlist, PlaylistId, Result};
use lapis_store::{CacheKey, Cached, Profile, Reply};
use serde::{Serialize, de::DeserializeOwned};

use crate::app::network::Back;
use crate::services::{services, trusts_recent};

pub const HOUR: Duration = Duration::from_secs(60 * 60);
pub const DAY: Duration = Duration::from_secs(24 * 60 * 60);

type Ask<T> = Rc<dyn Fn(&Arc<dyn Backend>) -> Answer<T>>;

type Kept<T> = Pin<Box<dyn Future<Output = Result<Option<Cached<T>>>>>>;

/// Where answers are cached between runs.
struct Shelf<T> {
    read: Box<dyn Fn(Profile) -> Kept<T>>,
    write: Box<dyn Fn(Profile, T) -> Reply<()>>,
}

pub struct Asked<T> {
    ask: Ask<T>,
    shelf: Option<Shelf<T>>,
    /// Older cached answers are discarded, in milliseconds since the epoch.
    fresh_since: i64,
    load: Load<T>,
    is_old: bool,
    /// When an answer arrived while there was nothing to show yet.
    pub came: Option<Instant>,
    asking: Task<()>,
}

/// An answer has arrived, or the request has failed.
pub struct Answered;

impl<T: 'static> EventEmitter<Answered> for Asked<T> {}

/// The current value could not be updated.
pub struct Stale(pub Error);

impl<T: 'static> EventEmitter<Stale> for Asked<T> {}

/// Waits for an answer. The cached value is shown until the answer arrives, or
/// in its place if the request fails, but never after a successful answer.
pub async fn or_kept<K, T>(
    kept: Option<impl Future<Output = Result<Option<Cached<K>>>>>,
    answer: Answer<T>,
    show: impl FnOnce(Cached<K>),
) -> Result<T> {
    enum First<K, T> {
        Kept(Option<Cached<K>>),
        Answer(Result<T>),
    }
    let mut answer = pin!(answer);
    let mut kept = pin!(async { kept?.await.ok().flatten() });
    let first = or(async { First::Kept(kept.as_mut().await) }, async {
        First::Answer(answer.as_mut().await)
    });
    match first.await {
        First::Answer(Ok(answer)) => Ok(answer),
        First::Answer(Err(error)) => {
            kept.await.map(show);
            Err(error)
        }
        First::Kept(kept) => {
            kept.map(show);
            answer.await
        }
    }
}

impl<T: Clone + Serialize + DeserializeOwned + Send + 'static> Asked<T> {
    /// Sends the request at once. The answer is cached under `key`.
    pub fn new(
        key: impl Fn() -> CacheKey<T> + 'static,
        ask: impl Fn(&Arc<dyn Backend>) -> Answer<T> + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::since(i64::MIN, Duration::ZERO, key, ask, cx)
    }

    /// Like [`Self::new`], for data that seldom changes: a cached answer younger
    /// than `lasts` is used, and no request is sent before [`Self::again`].
    pub fn lasting(
        lasts: Duration,
        key: impl Fn() -> CacheKey<T> + 'static,
        ask: impl Fn(&Arc<dyn Backend>) -> Answer<T> + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::since(i64::MIN, lasts, key, ask, cx)
    }

    /// Like [`Self::lasting`], for data that expires at a certain time: anything
    /// cached before `fresh_since` is not shown.
    pub fn since(
        fresh_since: i64,
        lasts: Duration,
        key: impl Fn() -> CacheKey<T> + 'static,
        ask: impl Fn(&Arc<dyn Backend>) -> Answer<T> + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let key = Rc::new(key);
        let read = key.clone();
        let shelf = Shelf {
            read: Box::new(move |profile| Box::pin(profile.cached(read()))),
            write: Box::new(move |profile, value| profile.cache(key(), value)),
        };
        Self::build(Some(shelf), fresh_since, lasts, ask, cx)
    }
}

/// For large values that are drawn as a whole: they are shared, not copied.
impl<T: Clone + Send + Sync + 'static> Asked<Arc<T>> {
    pub fn shared(
        key: impl Fn() -> CacheKey<T> + 'static,
        ask: impl Fn(&Arc<dyn Backend>) -> Answer<T> + 'static,
        cx: &mut Context<Self>,
    ) -> Self
    where
        T: Serialize + DeserializeOwned,
    {
        let key = Rc::new(key);
        let write = key.clone();
        Self::shelved(
            move |profile| profile.cached(key()),
            move |profile, value| profile.cache(write(), value),
            ask,
            cx,
        )
    }

    fn shelved(
        read: impl Fn(Profile) -> Reply<Option<Cached<T>>> + 'static,
        write: impl Fn(Profile, T) -> Reply<()> + 'static,
        ask: impl Fn(&Arc<dyn Backend>) -> Answer<T> + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let share = |kept: Cached<T>| Cached {
            value: Arc::new(kept.value),
            saved_at: kept.saved_at,
        };
        let shelf = Shelf {
            read: Box::new(move |profile| {
                let kept = read(profile);
                Box::pin(async move { Ok(kept.await?.map(share)) })
            }),
            write: Box::new(move |profile, value: Arc<T>| {
                write(profile, Arc::unwrap_or_clone(value))
            }),
        };
        let ask = move |it: &Arc<dyn Backend>| -> Answer<Arc<T>> {
            let answer = ask(it);
            Box::pin(async move { answer.await.map(Arc::new) })
        };
        Self::build(Some(shelf), i64::MIN, Duration::ZERO, ask, cx)
    }
}

impl Asked<Arc<Playlist>> {
    /// Playlists are cached separately, so that each can be looked up by its id.
    pub fn playlist(id: PlaylistId, cx: &mut Context<Self>) -> Self {
        Self::shelved(
            move |profile| profile.cached_playlist(id),
            |profile, playlist| profile.cache_playlist(playlist),
            move |it| it.playlist(id),
            cx,
        )
    }
}

impl Asked<Playlist> {
    /// For places that show only the first `count` songs. `ask` must make sure
    /// that the answer includes them.
    pub fn first_songs(
        id: PlaylistId,
        count: usize,
        ask: impl Fn(&Arc<dyn Backend>) -> Answer<Playlist> + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let shelf = Shelf {
            read: Box::new(move |profile| {
                let kept = profile.cached_playlist(id);
                Box::pin(async move {
                    let mut kept = kept.await?;
                    if let Some(kept) = &mut kept {
                        kept.value.songs.truncate(count);
                    }
                    Ok(kept)
                })
            }),
            write: Box::new(|profile, playlist| profile.cache_playlist(playlist)),
        };
        Self::build(Some(shelf), i64::MIN, HOUR, ask, cx)
    }
}

impl<T: Clone + Send + 'static> Asked<T> {
    /// For answers that are not cached.
    pub fn fleeting(
        ask: impl Fn(&Arc<dyn Backend>) -> Answer<T> + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(None, i64::MIN, Duration::ZERO, ask, cx)
    }

    /// For values that are known up front and never requested.
    pub fn given(value: T) -> Self {
        Self::with(None, i64::MIN, |_| Box::pin(pending()), Load::ready(value))
    }

    fn with(
        shelf: Option<Shelf<T>>,
        fresh_since: i64,
        ask: impl Fn(&Arc<dyn Backend>) -> Answer<T> + 'static,
        load: Load<T>,
    ) -> Self {
        Self {
            ask: Rc::new(ask),
            shelf,
            fresh_since,
            load,
            is_old: false,
            came: None,
            asking: Task::ready(()),
        }
    }

    fn build(
        shelf: Option<Shelf<T>>,
        fresh_since: i64,
        lasts: Duration,
        ask: impl Fn(&Arc<dyn Backend>) -> Answer<T> + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::with(shelf, fresh_since, ask, Load::default());
        if services(cx).is_example() {
            return this;
        }
        let network = services(cx).network.clone();
        cx.subscribe(&network, |this, _, _: &Back, cx| {
            let error = this.load.error();
            if error.is_some_and(|error| error.kind == ErrorKind::Offline) {
                this.again(cx);
            }
        })
        .detach();
        if lasts.is_zero() || !trusts_recent(cx) {
            this.again(cx);
        } else {
            this.recall(lasts, cx);
        }
        this
    }

    /// Uses the cached answer if it is recent enough, or sends the request.
    fn recall(&mut self, lasts: Duration, cx: &mut Context<Self>) {
        let Some(shelf) = &self.shelf else {
            return self.again(cx);
        };
        self.load.begin();
        let kept = (shelf.read)(services(cx).engine.profile());
        self.asking = cx.spawn(async move |this, cx| {
            let kept = kept.await.ok().flatten();
            let _ = this.update(cx, |this, cx| {
                match kept.filter(|it| it.saved_at >= this.fresh_since && it.is_within(lasts)) {
                    Some(kept) => {
                        this.load = Load::ready(kept.value);
                        this.is_old = true;
                        cx.emit(Answered);
                        cx.notify();
                    }
                    None => {
                        // This code runs inside that task, which must not be
                        // dropped while it runs.
                        std::mem::replace(&mut this.asking, Task::ready(())).detach();
                        this.again(cx);
                    }
                }
            });
        });
    }

    pub fn load(&self) -> &Load<T> {
        &self.load
    }

    pub fn value(&self) -> Option<&T> {
        self.load.value()
    }

    /// Whether the value is from the cache and may be outdated.
    pub fn is_old(&self) -> bool {
        self.is_old
    }

    /// Updates the value and the cache after the user changed it at the service.
    pub fn change(&mut self, change: impl FnOnce(&mut T), cx: &mut Context<Self>) {
        if let Some(value) = self.load.value_mut() {
            change(value);
            let value = value.clone();
            self.keep(services(cx).engine.profile(), value);
            cx.notify();
        }
    }

    /// Sends the request again. The current value stays until a new one arrives.
    pub fn again(&mut self, cx: &mut Context<Self>) {
        self.load.begin();
        cx.notify();
        let services = services(cx);
        let answer = services.ask(&*self.ask);
        // Another account may be signed in by the time the answer arrives.
        let profile = services.engine.profile();
        let kept = (self.shelf.as_ref()).filter(|_| self.load.value().is_none());
        let kept = kept.map(|shelf| (shelf.read)(profile.clone()));
        let fresh_since = self.fresh_since;
        self.asking = cx.spawn(async move |this, cx| {
            let answer = or_kept(kept, answer, |kept| {
                if kept.saved_at < fresh_since {
                    return;
                }
                let _ = this.update(cx, |this, cx| {
                    this.load = Load::kept(kept.value);
                    this.is_old = true;
                    cx.emit(Answered);
                    cx.notify();
                });
            });
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| this.answered(answer, profile, cx));
        });
    }

    /// Requests a new value and clears the current one, so that the page shows
    /// that it is loading.
    pub fn renew(&mut self, cx: &mut Context<Self>) {
        self.load.clear();
        // Skip the cache, which holds the value that was just cleared.
        let shelf = self.shelf.take();
        self.again(cx);
        self.shelf = shelf;
    }

    fn answered(&mut self, answer: Result<T>, profile: Profile, cx: &mut Context<Self>) {
        match &answer {
            Ok(value) => {
                self.is_old = false;
                self.keep(profile, value.clone());
                if self.load.value().is_none() {
                    self.came = Some(Instant::now());
                }
            }
            Err(error) if error.is_gone() => self.load.clear(),
            Err(error) if self.load.value().is_some() => cx.emit(Stale(error.clone())),
            Err(_) => {}
        }
        self.load.finish(answer);
        cx.emit(Answered);
        cx.notify();
    }

    fn keep(&self, profile: Profile, value: T) {
        if let Some(shelf) = &self.shelf {
            // The write completes even if the reply is dropped.
            drop((shelf.write)(profile, value));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::future::ready;

    use futures_lite::future::{block_on, yield_now};

    use super::*;

    /// Returns what is shown before the answer, and the answer, if reading from
    /// disk takes `times` polls.
    fn see(times: usize, answer: Result<u32>) -> (Vec<u32>, Result<u32>) {
        let kept = async {
            for _ in 0..times {
                yield_now().await;
            }
            Ok(Some(Cached {
                value: 1,
                saved_at: 0,
            }))
        };
        let shown = RefCell::new(Vec::new());
        let answer = or_kept(Some(kept), Box::pin(ready(answer)), |kept| {
            shown.borrow_mut().push(kept.value);
        });
        let answer = block_on(answer);
        (shown.into_inner(), answer)
    }

    #[test]
    fn what_is_kept_comes_before_the_answer_or_in_its_place() {
        assert_eq!(see(0, Ok(2)), (vec![1], Ok(2)));
        assert_eq!(see(3, Ok(2)), (vec![], Ok(2)));
        let failure = Error::new(ErrorKind::Offline, "made up");
        assert_eq!(see(3, Err(failure.clone())), (vec![1], Err(failure)));
    }
}

#[cfg(all(test, feature = "devtools"))]
mod window_tests {
    use std::cell::Cell;

    use gpui::{AppContext as _, Entity, TestAppContext};
    use lapis_model::SongId;

    use super::*;
    use crate::made_up;

    #[gpui::test]
    fn what_is_young_will_do_and_stays_when_there_is_no_answer(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let asks = Rc::new(Cell::new(0));
        // It succeeds twice and then fails.
        let ask = move |_: &Arc<dyn Backend>| -> Answer<Vec<SongId>> {
            asks.set(asks.get() + 1);
            let answer = match asks.get() {
                count @ 1..=2 => Ok(vec![SongId(count)]),
                _ => Err(Error::new(ErrorKind::Server, "made up")),
            };
            Box::pin(std::future::ready(answer))
        };
        let key = CacheKey::liked_songs;
        let shows = |asked: &Entity<Asked<Vec<SongId>>>, cx: &mut TestAppContext| {
            made_up::until(cx, "an answer", |cx| !asked.read(cx).load().is_loading());
            asked.read_with(cx, |asked, _| asked.value().map(|songs| songs[0].0))
        };
        let first = cx.new(|cx| Asked::lasting(HOUR, key, ask.clone(), cx));
        assert_eq!(shows(&first, cx), Some(1));

        let second = cx.new(|cx| Asked::lasting(HOUR, key, ask.clone(), cx));
        assert_eq!(shows(&second, cx), Some(1));
        for _ in 0..2 {
            second.update(cx, |asked, cx| asked.again(cx));
            assert_eq!(shows(&second, cx), Some(2));
        }

        // Like the daily recommendations on the next day.
        let old = cx.new(|cx| Asked::since(i64::MAX, HOUR, key, ask, cx));
        assert_eq!(shows(&old, cx), None);
    }
}
