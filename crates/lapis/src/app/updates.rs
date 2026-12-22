//! New versions of the program. There is no place yet that they are published
//! at, so nobody is asked for them; only a development build can pretend.

use std::sync::Arc;

use gpui::{App, AppContext as _, Context, Entity, Global, SharedString, Task};

use crate::data::days;
use crate::seams;
use crate::services::services;

#[cfg_attr(
    not(feature = "devtools"),
    allow(dead_code, reason = "there is none before one is published")
)]
#[derive(Debug, PartialEq)]
pub struct Release {
    pub version: SharedString,
    /// Like `2026-12-19`.
    pub published_on: SharedString,
    /// Bytes to load.
    pub size: u64,
    pub changes: Vec<SharedString>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub enum Stage {
    /// Since the program was started nobody has.
    #[default]
    Unasked,
    Asking,
    /// There is nobody to ask.
    Nowhere,
    Newest,
    Failed,
    New(Arc<Release>),
    /// How much of it is here, from 0 to 1.
    Loading(Arc<Release>, f32),
    /// It takes over at the next start.
    Ready(Arc<Release>),
}

#[derive(Default)]
pub struct Updates {
    stage: Stage,
    asked_at: Option<i64>,
    work: Option<Task<()>>,
}

struct Installed(Entity<Updates>);

impl Global for Installed {}

/// Call once, when the settings are there.
pub fn start(cx: &mut App) {
    let updates = cx.new(|_| Updates::default());
    cx.set_global(Installed(updates.clone()));
    if seams::has_releases(cx) && services(cx).settings.read(cx).system.check_updates {
        updates.update(cx, |updates, cx| updates.check(cx));
    }
}

pub fn updates(cx: &App) -> Entity<Updates> {
    cx.global::<Installed>().0.clone()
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
        matches!(self.stage, Stage::New(_) | Stage::Ready(_))
    }

    fn show(&mut self, stage: Stage, cx: &mut Context<Self>) {
        self.stage = stage;
        cx.notify();
    }

    /// Looks for a new version.
    pub fn check(&mut self, cx: &mut Context<Self>) {
        let Some(answer) = seams::newest_release(cx) else {
            return self.show(Stage::Nowhere, cx);
        };
        self.show(Stage::Asking, cx);
        self.work = Some(cx.spawn(async move |this, cx| {
            let stage = match answer.await {
                Ok(Some(release)) => Stage::New(Arc::new(release)),
                Ok(None) => Stage::Newest,
                Err(()) => Stage::Failed,
            };
            let _ = this.update(cx, |this, cx| {
                this.asked_at = Some(days::stamp());
                this.show(stage, cx);
            });
        }));
    }

    /// Loads the one that was found.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        let Stage::New(release) = &self.stage else {
            return;
        };
        let release = release.clone();
        let parts = seams::load_release(&release, cx);
        self.work = Some(cx.spawn(async move |this, cx| {
            while let Ok(part) = parts.recv().await {
                let stage = Stage::Loading(release.clone(), part);
                let _ = this.update(cx, |this, cx| this.show(stage, cx));
            }
            let _ = this.update(cx, |this, cx| this.show(Stage::Ready(release), cx));
        }));
    }

    /// Goes over to the one that was loaded.
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        self.show(Stage::Newest, cx);
    }
}
