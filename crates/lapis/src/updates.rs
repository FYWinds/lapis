//! New versions of the program. There is no place yet that they are published
//! at, so nobody is asked for them; only a development build can pretend.

#![cfg_attr(
    not(feature = "devtools"),
    allow(
        dead_code,
        reason = "there are no new versions before they are published"
    )
)]

use std::sync::Arc;

use gpui::{App, AppContext as _, Context, Entity, Global, SharedString, Task};

use crate::services::services;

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
    if has_source(cx) && services(cx).settings.read(cx).system.check_updates {
        updates.update(cx, |updates, cx| updates.check(cx));
    }
}

pub fn updates(cx: &App) -> Entity<Updates> {
    cx.global::<Installed>().0.clone()
}

/// Whether there is a place that new versions are published at.
pub fn has_source(cx: &App) -> bool {
    #[cfg(feature = "devtools")]
    {
        crate::fixtures::pretend(cx).releases.is_some()
    }
    #[cfg(not(feature = "devtools"))]
    {
        let _ = cx;
        false
    }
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
        #[cfg(feature = "devtools")]
        if has_source(cx) {
            self.pretend_to_check(cx);
            return;
        }
        self.show(Stage::Nowhere, cx);
    }

    /// Loads the one that was found.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        #[cfg(feature = "devtools")]
        self.pretend_to_load(cx);
        #[cfg(not(feature = "devtools"))]
        let _ = cx;
    }

    /// Goes over to the one that was loaded.
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        self.show(Stage::Newest, cx);
    }
}

#[cfg(feature = "devtools")]
impl Updates {
    fn pretend_to_check(&mut self, cx: &mut Context<Self>) {
        use crate::fixtures::Releases;

        self.show(Stage::Asking, cx);
        let release = || Release {
            version: "0.2.0".into(),
            published_on: "2026-12-19".into(),
            size: 38 << 20,
            changes: vec![
                "桌面歌词可以显示翻译".into(),
                "均衡器可以存自己的预设".into(),
                "修好了换输出设备时偶尔没有声音".into(),
            ],
        };
        self.work = Some(cx.spawn(async move |this, cx| {
            let takes = std::time::Duration::from_millis(1_100);
            cx.background_executor().timer(takes).await;
            let _ = this.update(cx, |this, cx| {
                this.asked_at = Some(jiff::Timestamp::now().as_millisecond());
                let stage = match crate::fixtures::pretend(cx).releases {
                    None => Stage::Nowhere,
                    Some(Releases::Newest) => Stage::Newest,
                    Some(Releases::New) => Stage::New(Arc::new(release())),
                    Some(Releases::Unreachable) => Stage::Failed,
                };
                this.show(stage, cx);
            });
        }));
    }

    fn pretend_to_load(&mut self, cx: &mut Context<Self>) {
        let Stage::New(release) = &self.stage else {
            return;
        };
        let release = release.clone();
        self.work = Some(cx.spawn(async move |this, cx| {
            for step in 0..12 {
                let part = step as f32 * 0.09;
                let stage = Stage::Loading(release.clone(), part);
                let _ = this.update(cx, |this, cx| this.show(stage, cx));
                let pause = std::time::Duration::from_millis(160);
                cx.background_executor().timer(pause).await;
            }
            let _ = this.update(cx, |this, cx| this.show(Stage::Ready(release), cx));
        }));
    }
}
