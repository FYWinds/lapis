//! One thing a page asks the service for: a section, a tile, a list. Each is
//! asked for by itself, shows what was kept from last time until the answer is
//! there, and can fail and be asked for again without the others.

use std::rc::Rc;
use std::time::Instant;

use gpui::{AppContext as _, Context, EventEmitter, Task};
use lapis_model::{Answer, Backend, ErrorKind, Load, Playlist, PlaylistId, Result};
use lapis_store::{CacheKey, Cached, Profile, Reply};
use serde::{Serialize, de::DeserializeOwned};

use crate::network;
use crate::services::services;

type Ask<T> = Rc<dyn Fn(&dyn Backend) -> Answer<T>>;

/// Where answers are kept between runs.
struct Shelf<T> {
    read: Box<dyn Fn(Profile) -> Reply<Option<Cached<T>>>>,
    write: Box<dyn Fn(Profile, T) -> Reply<()>>,
}

pub struct Asked<T> {
    ask: Ask<T>,
    shelf: Option<Shelf<T>>,
    /// What was kept before this is of no use any more, in milliseconds.
    fresh_since: i64,
    load: Load<T>,
    /// When there was an answer to a question somebody waited for.
    pub came: Option<Instant>,
    asking: Task<()>,
}

/// An answer is there, which may be that there is none.
pub struct Answered;

impl<T: 'static> EventEmitter<Answered> for Asked<T> {}

impl<T: Clone + Serialize + DeserializeOwned + Send + 'static> Asked<T> {
    /// Asks at once. `key` is what the answer is kept as.
    pub fn new(
        key: impl Fn() -> CacheKey<T> + 'static,
        ask: impl Fn(&dyn Backend) -> Answer<T> + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::since(i64::MIN, key, ask, cx)
    }

    /// The same for what is out of date some day: what was kept before
    /// `fresh_since` is not shown.
    pub fn since(
        fresh_since: i64,
        key: impl Fn() -> CacheKey<T> + 'static,
        ask: impl Fn(&dyn Backend) -> Answer<T> + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let key = Rc::new(key);
        let read = key.clone();
        let shelf = Shelf {
            read: Box::new(move |profile| profile.cached(read())),
            write: Box::new(move |profile, value| profile.cache(key(), value)),
        };
        Self::build(Some(shelf), fresh_since, ask, cx)
    }
}

impl Asked<Playlist> {
    /// Playlists are kept where each can be found by itself.
    pub fn playlist(id: PlaylistId, cx: &mut Context<Self>) -> Self {
        let shelf = Shelf {
            read: Box::new(move |profile: Profile| profile.cached_playlist(id)),
            write: Box::new(|profile: Profile, value| profile.cache_playlist(value)),
        };
        Self::build(Some(shelf), i64::MIN, move |it| it.playlist(id), cx)
    }
}

impl<T: Clone + Send + 'static> Asked<T> {
    /// For what is not kept.
    pub fn fleeting(
        ask: impl Fn(&dyn Backend) -> Answer<T> + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(None, i64::MIN, ask, cx)
    }

    fn build(
        shelf: Option<Shelf<T>>,
        fresh_since: i64,
        ask: impl Fn(&dyn Backend) -> Answer<T> + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            ask: Rc::new(ask),
            shelf,
            fresh_since,
            load: Load::default(),
            came: None,
            asking: Task::ready(()),
        };
        let network = services(cx).network.clone();
        cx.observe(&network, |this, network, cx| {
            let is_missing = (this.load.error()).is_some_and(|it| it.kind == ErrorKind::Offline);
            if is_missing && !network.read(cx).is_offline() {
                this.again(cx);
            }
        })
        .detach();
        this.again(cx);
        this
    }

    pub fn load(&self) -> &Load<T> {
        &self.load
    }

    pub fn value(&self) -> Option<&T> {
        self.load.value()
    }

    /// Changes what is shown and kept, when the user changed it at the service.
    pub fn change(&mut self, change: impl FnOnce(&mut T), cx: &mut Context<Self>) {
        if let Some(value) = self.load.value_mut() {
            change(value);
            let value = value.clone();
            self.keep(&value, cx);
            cx.notify();
        }
    }

    /// Asks again. What is there stays until there is something else.
    pub fn again(&mut self, cx: &mut Context<Self>) {
        self.load.begin();
        cx.notify();
        let services = services(cx);
        let answer = (self.ask)(services.backend());
        let kept = (self.shelf.as_ref()).filter(|_| self.load.value().is_none());
        let kept = kept.map(|shelf| (shelf.read)(services.engine.profile()));
        let fresh_since = self.fresh_since;
        self.asking = cx.spawn(async move |this, cx| {
            let mut answer = std::pin::pin!(answer);
            // What is kept only counts while it is the first to be there.
            let kept = async {
                if let Some(kept) = kept
                    && let Ok(Some(kept)) = kept.await
                    && kept.saved_at >= fresh_since
                {
                    let _ = this.update(cx, |this, cx| {
                        this.load = Load::ready(kept.value);
                        this.load.begin();
                        cx.emit(Answered);
                        cx.notify();
                    });
                }
                None
            };
            let first = futures_lite::future::or(kept, async { Some((&mut answer).await) }).await;
            let answer = match first {
                Some(answer) => answer,
                None => answer.await,
            };
            let _ = this.update(cx, |this, cx| this.answered(answer, cx));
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

    fn answered(&mut self, answer: Result<T>, cx: &mut Context<Self>) {
        network::heard(&answer, cx);
        if let Ok(value) = &answer {
            self.keep(value, cx);
            if self.load.value().is_none() {
                self.came = Some(Instant::now());
            }
        }
        self.load.finish(answer);
        cx.emit(Answered);
        cx.notify();
    }

    fn keep(&self, value: &T, cx: &Context<Self>) {
        let Some(shelf) = &self.shelf else { return };
        let kept = (shelf.write)(services(cx).engine.profile(), value.clone());
        cx.background_spawn(async move {
            if let Err(error) = kept.await {
                log::warn!("an answer was not kept: {error}");
            }
        })
        .detach();
    }
}
