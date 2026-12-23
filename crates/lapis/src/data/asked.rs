//! One thing a page asks the service for: a section, a tile, a list. Each is
//! asked for by itself, shows what was kept from last time until the answer is
//! there, and can fail and be asked for again without the others.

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

/// Where answers are kept between runs.
struct Shelf<T> {
    read: Box<dyn Fn(Profile) -> Kept<T>>,
    write: Box<dyn Fn(Profile, T) -> Reply<()>>,
}

pub struct Asked<T> {
    ask: Ask<T>,
    shelf: Option<Shelf<T>>,
    /// What was kept before this is of no use any more, in milliseconds.
    fresh_since: i64,
    load: Load<T>,
    is_old: bool,
    /// When there was an answer to a question somebody waited for.
    pub came: Option<Instant>,
    asking: Task<()>,
}

/// An answer is there, which may be that there is none.
pub struct Answered;

impl<T: 'static> EventEmitter<Answered> for Asked<T> {}

/// What is there could not be brought up to date.
pub struct Stale(pub Error);

impl<T: 'static> EventEmitter<Stale> for Asked<T> {}

/// Waits for an answer. What is kept from last time is shown until then, or in
/// its place if there is none; but not after it.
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
    /// Asks at once. `key` is what the answer is kept as.
    pub fn new(
        key: impl Fn() -> CacheKey<T> + 'static,
        ask: impl Fn(&Arc<dyn Backend>) -> Answer<T> + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::since(i64::MIN, Duration::ZERO, key, ask, cx)
    }

    /// The same for what seldom changes: what was kept so short a time ago will
    /// do, and nobody is asked before [`Self::again`].
    pub fn lasting(
        lasts: Duration,
        key: impl Fn() -> CacheKey<T> + 'static,
        ask: impl Fn(&Arc<dyn Backend>) -> Answer<T> + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::since(i64::MIN, lasts, key, ask, cx)
    }

    /// The same for what is out of date some day: what was kept before
    /// `fresh_since` is not shown.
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

/// For what is large and drawn as a whole: it is passed on without a copy.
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
    /// Playlists are kept where each can be found by itself.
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
    /// The same where no more than the first songs are shown. `ask` sees to it
    /// that those come with it.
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
    /// For what is not kept.
    pub fn fleeting(
        ask: impl Fn(&Arc<dyn Backend>) -> Answer<T> + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(None, i64::MIN, Duration::ZERO, ask, cx)
    }

    /// For what is there from the start, of which nobody is asked.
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

    /// Takes what is kept if that is young enough, and asks otherwise.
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
                        // This is the end of that task, which must not be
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

    /// What is there is from last time, and may not be so any more.
    pub fn is_old(&self) -> bool {
        self.is_old
    }

    /// Changes what is shown and kept, when the user changed it at the service.
    pub fn change(&mut self, change: impl FnOnce(&mut T), cx: &mut Context<Self>) {
        if let Some(value) = self.load.value_mut() {
            change(value);
            let value = value.clone();
            self.keep(services(cx).engine.profile(), value);
            cx.notify();
        }
    }

    /// Asks again. What is there stays until there is something else.
    pub fn again(&mut self, cx: &mut Context<Self>) {
        self.load.begin();
        cx.notify();
        let services = services(cx);
        let answer = services.ask(&*self.ask);
        // Somebody else may be signed in when the answer is there.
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

    /// Forgets what is there, so that one sees that something else is coming.
    pub fn renew(&mut self, cx: &mut Context<Self>) {
        self.load.clear();
        // What is kept is what was just there.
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
            // It is written whether or not anybody waits.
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

    async fn kept(times: usize) -> Result<Option<Cached<u32>>> {
        for _ in 0..times {
            yield_now().await;
        }
        Ok(Some(Cached {
            value: 1,
            saved_at: 0,
        }))
    }

    fn see(
        kept: impl Future<Output = Result<Option<Cached<u32>>>>,
        answer: Result<u32>,
    ) -> (Vec<u32>, Result<u32>) {
        let shown = RefCell::new(Vec::new());
        let answer = or_kept(Some(kept), Box::pin(ready(answer)), |kept| {
            shown.borrow_mut().push(kept.value);
        });
        let answer = block_on(answer);
        (shown.into_inner(), answer)
    }

    #[test]
    fn what_is_kept_comes_before_the_answer_or_not_at_all() {
        assert_eq!(see(kept(0), Ok(2)), (vec![1], Ok(2)));
        assert_eq!(see(kept(3), Ok(2)), (vec![], Ok(2)));
    }

    #[test]
    fn what_is_kept_is_waited_for_when_there_is_no_answer() {
        let failure = Error::new(ErrorKind::Offline, "made up");
        let (shown, answer) = see(kept(3), Err(failure.clone()));
        assert_eq!((shown, answer), (vec![1], Err(failure)));
    }
}

#[cfg(all(test, feature = "devtools"))]
mod window_tests {
    use std::cell::{Cell, RefCell};

    use gpui::{App, AppContext as _, TestAppContext};
    use lapis_model::SongId;

    use super::*;
    use crate::made_up;

    #[gpui::test]
    fn old_content_stays_until_the_thing_is_gone(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let failure = Rc::new(Cell::new(None::<ErrorKind>));
        let answer = {
            let failure = failure.clone();
            move |_: &Arc<dyn Backend>| -> Answer<Vec<SongId>> {
                let answer = failure
                    .get()
                    .map_or(Ok(vec![SongId(7)]), |kind| Err(Error::new(kind, "")));
                Box::pin(std::future::ready(answer))
            }
        };
        let key = CacheKey::liked_songs;
        let asked = cx.new(|cx| Asked::new(key, answer, cx));
        let stale = Rc::new(RefCell::new(Vec::new()));
        let heard = stale.clone();
        cx.update(|cx| {
            cx.subscribe(&asked, move |_, Stale(error), _| {
                heard.borrow_mut().push(error.kind)
            })
            .detach();
        });
        let mut again = |now: Option<ErrorKind>| {
            failure.set(now);
            asked.update(cx, |asked, cx| asked.again(cx));
            made_up::until(cx, "an answer", |cx| !asked.read(cx).load().is_loading());
            asked.read_with(cx, |asked, _| {
                (
                    asked.value().map(Vec::len),
                    asked.load().error().map(|it| it.kind),
                )
            })
        };

        assert_eq!(again(None), (Some(1), None));
        let server = ErrorKind::Server;
        assert_eq!(again(Some(server)), (Some(1), Some(server)));
        let gone = ErrorKind::NotFound;
        assert_eq!(again(Some(gone)), (None, Some(gone)));
        assert_eq!(*stale.borrow(), [server]);
    }

    #[gpui::test]
    fn what_is_young_is_not_asked_for_until_somebody_wants_it(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let asks = Rc::new(Cell::new(0));
        let ask = {
            let asks = asks.clone();
            move |_: &Arc<dyn Backend>| -> Answer<Vec<SongId>> {
                asks.set(asks.get() + 1);
                Box::pin(std::future::ready(Ok(vec![SongId(asks.get())])))
            }
        };
        let key = CacheKey::liked_songs;
        let is_there = |asked: &gpui::Entity<Asked<Vec<SongId>>>, cx: &mut TestAppContext| {
            made_up::until(cx, "an answer", |cx| !asked.read(cx).load().is_loading());
            asked.read_with(cx, |asked, _| asked.value().cloned())
        };
        let first = cx.new(|cx| Asked::lasting(HOUR, key, ask.clone(), cx));
        assert_eq!(is_there(&first, cx), Some(vec![SongId(1)]));

        let second = cx.new(|cx| Asked::lasting(HOUR, key, ask.clone(), cx));
        assert_eq!(is_there(&second, cx), Some(vec![SongId(1)]));
        second.update(cx, |asked, cx| asked.again(cx));
        assert_eq!(is_there(&second, cx), Some(vec![SongId(2)]));

        let old = cx.new(|cx| Asked::since(i64::MAX, HOUR, key, ask, cx));
        assert_eq!(is_there(&old, cx), Some(vec![SongId(3)]));
    }

    #[gpui::test]
    fn a_network_that_comes_and_goes_is_not_asked_all_the_time(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let asks = Rc::new(Cell::new(0));
        let counted = asks.clone();
        let asked = cx.new(|cx| {
            let ask = move |_: &Arc<dyn Backend>| -> Answer<u32> {
                counted.set(counted.get() + 1);
                Box::pin(std::future::ready(Err(Error::new(ErrorKind::Offline, ""))))
            };
            Asked::fleeting(ask, cx)
        });
        let offline = |cx: &App| services(cx).network.read(cx).is_offline();
        for _ in 0..5 {
            cx.update(|cx| {
                services(cx)
                    .engine
                    .heard(&Error::new(ErrorKind::Offline, ""))
            });
            made_up::until(cx, "no network", offline);
            // Something else gets through.
            let other = cx.update(|cx| {
                services(cx).ask(|_| -> Answer<()> { Box::pin(std::future::ready(Ok(()))) })
            });
            cx.foreground_executor()
                .spawn(async move { drop(other.await) })
                .detach();
            made_up::until(cx, "an answer", |cx| !asked.read(cx).load().is_loading());
            cx.run_until_parked();
        }
        assert!(asks.get() <= 2, "asked {} times", asks.get());
    }
}
