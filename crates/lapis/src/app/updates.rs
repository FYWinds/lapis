//! New versions of the program: whether there is one, and getting it when the
//! user wants to have it.

use std::sync::Arc;

use async_channel::Receiver;
use blocking::unblock;
use gpui::{App, AppContext as _, Context, Entity, Global, Task};
use lapis_ui::{Toast, ToastTone, toast};

use crate::data::days;
use crate::engine::{
    releases::{self, Found, Progress, Release, Trouble},
    setup::Home,
};
use crate::seams;
use crate::services::services;
use crate::text::app as text;

#[derive(Clone, Default)]
pub enum Stage {
    /// Since the program was started nobody has.
    #[default]
    Unasked,
    Asking,
    /// No version was ever published.
    Nowhere,
    Newest,
    Failed(Trouble),
    /// And why it could not be loaded, if that was tried.
    New(Arc<Release>, Option<Trouble>),
    Loading(Arc<Release>, Progress),
    /// It takes over at the next start.
    Ready(Arc<Release>),
}

/// A version on its way.
pub struct Load {
    /// Ends when nothing more is to come.
    pub progress: Receiver<Progress>,
    pub done: Task<Result<(), Trouble>>,
}

#[derive(Default)]
pub struct Updates {
    stage: Stage,
    asked_at: Option<i64>,
    /// The next version is to begin when this one ends.
    is_leaving: bool,
    work: Option<Task<()>>,
}

struct Installed(Entity<Updates>);

impl Global for Installed {}

/// Call once, when the settings are there.
pub fn start(cx: &mut App) {
    let updates = cx.new(|_| Updates::default());
    cx.set_global(Installed(updates.clone()));
    if Home::here().is_some_and(Home::has_failed) {
        log::error!("the new version could not take over");
        cx.defer(|cx| {
            let failed = Toast::new(text::not_updated()).description(text::not_updated_text());
            toast(cx, failed.tone(ToastTone::Error));
        });
    }
    if services(cx).settings.read(cx).system.check_updates {
        updates.update(cx, |updates, cx| updates.check(cx));
    }
}

pub fn updates(cx: &App) -> Entity<Updates> {
    cx.global::<Installed>().0.clone()
}

/// Whether another version is to begin when this one ends.
pub fn is_leaving(cx: &App) -> bool {
    let updates = cx.try_global::<Installed>();
    updates.is_some_and(|updates| updates.0.read(cx).is_leaving)
}

impl Updates {
    pub fn stage(&self) -> &Stage {
        &self.stage
    }

    /// When there was an answer, or none came.
    pub fn asked_at(&self) -> Option<i64> {
        self.asked_at
    }

    pub fn has_news(&self) -> bool {
        matches!(self.stage, Stage::New(..) | Stage::Ready(_))
    }

    fn show(&mut self, stage: Stage, cx: &mut Context<Self>) {
        self.stage = stage;
        cx.notify();
    }

    /// Looks for a new version.
    pub fn check(&mut self, cx: &mut Context<Self>) {
        let answer = seams::newest_release(cx).or_else(|| {
            let api = seams::releases()?;
            let proxy = services(cx).settings.read(cx).proxy.clone();
            let answer = unblock(move || releases::newest(&api, &proxy, Home::here()));
            Some(cx.background_spawn(answer))
        });
        let Some(answer) = answer else {
            return self.show(Stage::Nowhere, cx);
        };
        self.show(Stage::Asking, cx);
        self.work = Some(cx.spawn(async move |this, cx| {
            let stage = match answer.await {
                Ok(Found::Nothing) => Stage::Nowhere,
                Ok(Found::Newest) => Stage::Newest,
                Ok(Found::New(release)) => {
                    let is_here = release.package.as_ref().is_some_and(|it| it.is_here);
                    if is_here {
                        Stage::Ready(release)
                    } else {
                        Stage::New(release, None)
                    }
                }
                Err(trouble) => Stage::Failed(trouble),
            };
            let _ = this.update(cx, |this, cx| {
                this.asked_at = Some(days::stamp());
                this.show(stage, cx);
            });
        }));
    }

    /// Loads the one that was found.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        let Stage::New(release, _) = &self.stage else {
            return;
        };
        let release = release.clone();
        let Some(package) = &release.package else {
            return;
        };
        let nothing = Progress {
            size: package.size(),
            loaded: 0,
        };
        let load = seams::load_release(package, cx).or_else(|| load(release.clone(), cx));
        let Some(Load { progress, done }) = load else {
            return;
        };
        self.show(Stage::Loading(release.clone(), nothing), cx);
        self.work = Some(cx.spawn(async move |this, cx| {
            while let Ok(progress) = progress.recv().await {
                let stage = Stage::Loading(release.clone(), progress);
                let _ = this.update(cx, |this, cx| this.show(stage, cx));
            }
            let stage = match done.await {
                Ok(()) => Stage::Ready(release),
                Err(trouble) => Stage::New(release, Some(trouble)),
            };
            let _ = this.update(cx, |this, cx| this.show(stage, cx));
        }));
    }

    /// Goes over to the one that was loaded. This one ends as always, with
    /// everything written down, before any of its files is touched.
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        if seams::is_update_made_up(cx) {
            return self.show(Stage::Newest, cx);
        }
        self.is_leaving = true;
        cx.quit();
    }
}

fn load(release: Arc<Release>, cx: &App) -> Option<Load> {
    let home = Home::here()?;
    let proxy = services(cx).settings.read(cx).proxy.clone();
    let (tell, progress) = async_channel::bounded(1);
    let done = unblock(move || {
        let package = release.package.as_ref().ok_or(Trouble::Server)?;
        releases::load(package, &proxy, home, move |progress| {
            // Only the last one counts. Fails when nobody waits any more.
            let _ = tell.force_send(progress);
        })
    });
    Some(Load {
        progress,
        done: cx.background_spawn(done),
    })
}
