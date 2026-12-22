//! One thing a page asks the service for: a section, a tile, a list. Each is
//! asked for by itself, shows what was kept from last time until the answer is
//! there, and can fail and be asked for again without the others.

use std::rc::Rc;
use std::time::Instant;

use gpui::{AppContext as _, Context, EventEmitter, Task};
use lapis_model::{Answer, Backend, Load, Result};
use lapis_store::CacheKey;
use serde::{Serialize, de::DeserializeOwned};

use crate::network;
use crate::services::services;

type Ask<T> = Rc<dyn Fn(&dyn Backend) -> Answer<T>>;
type Key<T> = Rc<dyn Fn() -> CacheKey<T>>;

pub struct Asked<T> {
    ask: Ask<T>,
    key: Option<Key<T>>,
    load: Load<T>,
    /// When there was an answer to a question somebody waited for.
    pub came: Option<Instant>,
    asking: Task<()>,
}

/// An answer is there, which may be that there is none.
pub struct Answered;

impl<T: 'static> EventEmitter<Answered> for Asked<T> {}

impl<T: Clone + PartialEq + Send + Sync + Serialize + DeserializeOwned + 'static> Asked<T> {
    /// Asks at once. `key` is what the answer is kept as.
    pub fn new(
        key: impl Fn() -> CacheKey<T> + 'static,
        ask: impl Fn(&dyn Backend) -> Answer<T> + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(Some(Rc::new(key)), ask, cx)
    }

    /// The same for what is not kept.
    pub fn fleeting(
        ask: impl Fn(&dyn Backend) -> Answer<T> + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(None, ask, cx)
    }

    fn build(
        key: Option<Key<T>>,
        ask: impl Fn(&dyn Backend) -> Answer<T> + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            ask: Rc::new(ask),
            key,
            load: Load::default(),
            came: None,
            asking: Task::ready(()),
        };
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
        let answer = (self.ask)(&*services.backend());
        let kept = match &self.key {
            Some(key) if self.load.value().is_none() => {
                Some(services.engine.profile().cached(key()))
            }
            _ => None,
        };
        self.asking = cx.spawn(async move |this, cx| {
            let mut answer = std::pin::pin!(answer);
            // What is kept only counts while it is the first to be there.
            let kept = async {
                if let Some(kept) = kept
                    && let Ok(Some(kept)) = kept.await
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
        let key = self.key.take();
        self.again(cx);
        self.key = key;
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
        let Some(key) = &self.key else { return };
        let kept = services(cx).engine.profile().cache(key(), value.clone());
        cx.background_spawn(async move {
            if let Err(error) = kept.await {
                log::warn!("an answer was not kept: {error}");
            }
        })
        .detach();
    }
}
