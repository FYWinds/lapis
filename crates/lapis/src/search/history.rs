//! What was searched for before. Whoever shows or changes it asks here, so all
//! of them have the same.

use gpui::{App, Context, Task};
use lapis_model::Error;
use lapis_store::{PastSearch, Reply};
use lapis_ui::{IconName, Toast, ToastTone, toast};

use crate::services::services;
use crate::words;

pub struct History {
    /// The latest first. `None` until they are read.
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

    /// Everybody has their own.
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
                Err(error) => log::warn!("nobody knows what was searched for: {error}"),
            });
        });
    }

    pub fn add(&mut self, words: &str, cx: &mut Context<Self>) {
        let added = services(cx).engine.profile().add_search(words);
        self.once(added, cx, |added, _| {
            if let Err(error) = added {
                log::warn!("a search was not remembered: {error}");
            }
        });
    }

    /// What is read has to be from after the change.
    fn once(
        &mut self,
        done: Reply<()>,
        cx: &mut Context<Self>,
        then: impl FnOnce(Result<(), Error>, &mut Context<Self>) + 'static,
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
        let said = format!("已删除「{}」", gone.words);
        self.told(removed, "没能删除", said, vec![gone], cx);
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        let Some(gone) = self.past.replace(Vec::new()) else {
            return;
        };
        let cleared = services(cx).engine.profile().clear_searches();
        self.told(cleared, "没能清空", "已清空搜索历史".into(), gone, cx);
    }

    /// Says that they are gone once they are, with the way back.
    fn told(
        &mut self,
        done: Reply<()>,
        failed: &'static str,
        said: String,
        gone: Vec<PastSearch>,
        cx: &mut Context<Self>,
    ) {
        self.once(done, cx, move |done, cx| {
            if let Err(error) = done {
                return complain(failed, &error, cx);
            }
            let this = cx.weak_entity();
            let said = Toast::new(said).icon(IconName::Trash);
            let said = said.action("撤销", move |_, cx| {
                let _ = this.update(cx, |this, cx| this.restore(gone.clone(), cx));
            });
            toast(cx, said);
        });
    }

    fn restore(&mut self, gone: Vec<PastSearch>, cx: &mut Context<Self>) {
        let restored = services(cx).engine.profile().restore_searches(gone);
        self.once(restored, cx, |restored, cx| {
            if let Err(error) = restored {
                complain("没能撤销", &error, cx);
            }
        });
    }
}

fn complain(title: &'static str, error: &Error, cx: &mut App) {
    let failed = Toast::new(title).description(words::trouble(error));
    toast(cx, failed.tone(ToastTone::Error));
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use gpui::{Entity, TestAppContext};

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
        history.update(cx, |history, cx| {
            history.add("rain", cx);
            // They are kept by the millisecond.
            std::thread::sleep(std::time::Duration::from_millis(2));
            history.add("snow", cx);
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
            history.remove(last.expect("it is there"), cx);
        });
        assert_eq!(cx.read(|cx| words(&history, cx)), ["rain"]);
        let kept = cx.read(|cx| services(cx).engine.profile().searches());
        let kept = futures_lite::future::block_on(kept).expect("they can be read");
        assert_eq!(kept.len(), 1);
    }
}
