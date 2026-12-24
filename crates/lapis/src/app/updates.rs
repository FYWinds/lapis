//! Checks for new versions of the program and downloads them when the user asks.

use std::sync::Arc;

use async_channel::Receiver;
use blocking::unblock;
use gpui::{App, AppContext as _, Context, Entity, Global, Task};
use lapis_store::settings::{IS_PREVIEW, UpdateChannel};
use lapis_ui::{Toast, ToastTone, toast};

use crate::data::days;
use crate::engine::{
    releases::{self, Found, Progress, Release, Trouble},
    setup::Home,
};
use crate::seams;
use crate::services::services;
use crate::settings;
use crate::text::app as text;

#[derive(Clone, Default)]
pub enum Stage {
    /// Not checked since the program started.
    #[default]
    Unasked,
    Asking,
    /// This build does not check for updates.
    Off,
    /// There are no releases.
    Nowhere,
    Newest,
    Failed(Trouble),
    /// The error is set if a download was tried and failed.
    New(Arc<Release>, Option<Trouble>),
    Loading(Arc<Release>, Progress),
    /// Downloaded. It is installed at the next start.
    Ready(Arc<Release>),
}

/// A download in progress.
pub struct Load {
    /// Closed when the download ends.
    pub progress: Receiver<Progress>,
    pub done: Task<Result<(), Trouble>>,
}

#[derive(Default)]
pub struct Updates {
    stage: Stage,
    asked_at: Option<i64>,
    /// Whether the last check included preview builds.
    with_previews: bool,
    /// Whether to start the new version when this one exits.
    is_leaving: bool,
    work: Option<Task<()>>,
}

struct Installed(Entity<Updates>);

impl Global for Installed {}

/// Call this once, after the settings have been loaded.
pub fn start(cx: &mut App) {
    let settings = services(cx).settings.clone();
    // A preview build is followed by its stable release. Save the channel so that
    // users of a preview build keep getting previews after that.
    if IS_PREVIEW && settings.read(cx).system.update_channel.is_none() {
        settings::change(cx, |settings| {
            settings.system.update_channel = Some(UpdateChannel::Canary);
        });
    }
    let updates = cx.new(|cx| {
        cx.observe(&settings, |this: &mut Updates, _, cx| {
            this.follow_channel(cx)
        })
        .detach();
        Updates {
            with_previews: wants_previews(cx),
            ..Default::default()
        }
    });
    cx.set_global(Installed(updates.clone()));
    if Home::here().is_some_and(Home::has_failed) {
        log::error!("the new version could not be installed");
        cx.defer(|cx| {
            let failed = Toast::new(text::not_updated()).description(text::not_updated_text());
            toast(cx, failed.tone(ToastTone::Error));
        });
    }
    if services(cx).settings.read(cx).system.check_updates {
        updates.update(cx, |updates, cx| updates.check(cx));
    }
}

fn wants_previews(cx: &App) -> bool {
    let settings = services(cx).settings.read(cx);
    seams::updates_itself(cx) && *settings.system.channel() == UpdateChannel::Canary
}

pub fn updates(cx: &App) -> Entity<Updates> {
    cx.global::<Installed>().0.clone()
}

/// Whether a new version should be started when this one exits.
pub fn is_leaving(cx: &App) -> bool {
    let updates = cx.try_global::<Installed>();
    updates.is_some_and(|updates| updates.0.read(cx).is_leaving)
}

impl Updates {
    pub fn stage(&self) -> &Stage {
        &self.stage
    }

    /// Time of the last check, successful or not.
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

    /// Checks again if the update channel has changed since the last check,
    /// unless a download is running.
    fn follow_channel(&mut self, cx: &mut Context<Self>) {
        let is_other = wants_previews(cx) != self.with_previews;
        if is_other && !matches!(self.stage, Stage::Loading(..)) {
            self.check(cx);
        }
    }

    /// Looks for a new version.
    pub fn check(&mut self, cx: &mut Context<Self>) {
        let previews = wants_previews(cx);
        self.with_previews = previews;
        let answer = seams::newest_release(cx).or_else(|| {
            let api = seams::releases()?;
            let proxy = services(cx).settings.read(cx).proxy.clone();
            let answer = unblock(move || releases::newest(&api, &proxy, previews, Home::here()));
            Some(cx.background_spawn(answer))
        });
        let Some(answer) = answer else {
            return self.show(Stage::Off, cx);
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

    /// Downloads the new version.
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
            let _ = this.update(cx, |this, cx| {
                this.show(stage, cx);
                this.follow_channel(cx);
            });
        }));
    }

    /// Quits so that the downloaded version can be installed. This is a normal
    /// exit: everything is saved before any program file is replaced.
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
            // Only the latest progress matters. Fails if the receiver is gone.
            let _ = tell.force_send(progress);
        })
    });
    Some(Load {
        progress,
        done: cx.background_spawn(done),
    })
}
