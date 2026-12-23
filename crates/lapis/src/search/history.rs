//! The search history, shared by everything that shows or changes it.

use gpui::{Context, Task};
use lapis_store::{PastSearch, Reply};
use lapis_ui::{IconName, Toast, toast};

use crate::services::services;
use crate::{text, words};

pub struct History {
    /// Most recent first. `None` until loaded.
    past: Option<Vec<PastSearch>>,
    reading: Task<()>,
}

impl History {
    pub fn new() -> Self {
        Self {
            past: None,
            reading: Task::ready(()),
        }
    }

    pub fn past(&self) -> Option<&[PastSearch]> {
        self.past.as_deref()
    }

    /// Reloads the history after a change of account: each has its own.
    pub fn follow(&mut self, cx: &mut Context<Self>) {
        self.past = None;
        cx.notify();
        self.read(cx);
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        let past = services(cx).engine.profile().searches();
        self.reading = cx.spawn(async move |this, cx| {
            let past = past.await;
            let _ = this.update(cx, |this, cx| match past {
                Ok(past) => {
                    this.past = Some(past);
                    cx.notify();
                }
                Err(error) => log::warn!("could not load the search history: {error}"),
            });
        });
    }

    pub fn add(&mut self, words: &str, cx: &mut Context<Self>) {
        let added = services(cx).engine.profile().add_search(words);
        self.once(added, cx, |_, _| {});
    }

    /// Cancels a pending read and reads again once the change is done, so that
    /// outdated history is never shown.
    fn once(
        &mut self,
        done: Reply<()>,
        cx: &mut Context<Self>,
        then: impl FnOnce(lapis_model::Result<()>, &mut Context<Self>) + 'static,
    ) {
        self.reading = Task::ready(());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let done = done.await;
            let _ = this.update(cx, |this, cx| {
                then(done, cx);
                this.read(cx);
            });
        })
        .detach();
    }

    pub fn remove(&mut self, gone: PastSearch, cx: &mut Context<Self>) {
        if let Some(past) = &mut self.past {
            past.retain(|it| it.words != gone.words);
        }
        let removed = services(cx).engine.profile().remove_search(&gone.words);
        let said = text::search::deleted(&gone.words);
        self.told(removed, text::search::not_deleted(), said, vec![gone], cx);
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        let Some(gone) = self.past.replace(Vec::new()) else {
            return;
        };
        let cleared = services(cx).engine.profile().clear_searches();
        let said = text::search::cleared().into();
        self.told(cleared, text::search::not_cleared(), said, gone, cx);
    }

    /// Confirms the deletion once it is done, and offers to undo it.
    fn told(
        &mut self,
        done: Reply<()>,
        failed: &'static str,
        said: String,
        gone: Vec<PastSearch>,
        cx: &mut Context<Self>,
    ) {
        self.once(done, cx, move |done, cx: &mut Context<Self>| {
            if let Err(error) = done {
                return toast(cx, words::failed(failed, &error));
            }
            let this = cx.weak_entity();
            let said = Toast::new(said).icon(IconName::Trash);
            let said = said.action(text::common::undo(), move |_, cx| {
                let _ = this.update(cx, |this, cx| this.restore(gone.clone(), cx));
            });
            toast(cx, said);
        });
    }

    fn restore(&mut self, gone: Vec<PastSearch>, cx: &mut Context<Self>) {
        let restored = services(cx).engine.profile().restore_searches(gone);
        self.once(restored, cx, |restored, cx| {
            if let Err(error) = restored {
                toast(cx, words::failed(text::common::not_undone(), &error));
            }
        });
    }
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use gpui::{App, Entity, TestAppContext};

    use super::*;
    use crate::made_up;

    fn words(history: &Entity<History>, cx: &App) -> Vec<String> {
        let past = history.read(cx).past().unwrap_or_default();
        past.iter().map(|it| it.words.to_string()).collect()
    }

    #[gpui::test]
    fn what_is_cleared_comes_back(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let history = cx.read(|cx| services(cx).searches.clone());
        let past = |words: &str, at| PastSearch {
            words: words.into(),
            at,
        };
        history.update(cx, |history, cx| {
            history.restore(vec![past("rain", 1), past("snow", 2)], cx);
        });
        let has = |cx: &mut TestAppContext, expected: &[&str]| {
            made_up::until(cx, "the searches", |cx| words(&history, cx) == expected);
        };
        has(cx, &["snow", "rain"]);

        let gone = history.update(cx, |history, cx| {
            let gone = history.past().map(<[_]>::to_vec).unwrap_or_default();
            history.clear(cx);
            gone
        });
        assert_eq!(cx.read(|cx| words(&history, cx)).len(), 0);
        history.update(cx, |history, cx| history.restore(gone, cx));
        has(cx, &["snow", "rain"]);

        history.update(cx, |history, cx| {
            let last = history.past().map(|past| past[0].clone());
            history.remove(last.expect("the history has entries"), cx);
        });
        assert_eq!(cx.read(|cx| words(&history, cx)), ["rain"]);
        let kept = cx.read(|cx| services(cx).engine.profile().searches());
        let kept = futures_lite::future::block_on(kept).expect("the history can be read");
        assert_eq!(kept.len(), 1);
    }
}
