//! Checks for new versions of the program and downloads them when the user asks.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use async_channel::Receiver;
use blocking::unblock;
use gpui::{App, AppContext as _, Context, Entity, Global, Task};
use lapis_store::settings::{IS_PREVIEW, UpdateChannel};
use lapis_ui::{Toast, ToastTone, toast};

use crate::app::network::Back;
use crate::data::days;
use crate::engine::{
    releases::{self, Found, Progress, Release, Trouble},
    setup::Home,
};
use crate::seams;
use crate::services::services;
use crate::settings;
use crate::text::app as text;

/// Interval between automatic checks.
const EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// Retry interval while the update server cannot be reached. [`Back`] alone is not
/// enough, because it is only emitted if the music service was unreachable too.
const AGAIN: Duration = Duration::from_secs(10 * 60);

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
    /// When the next automatic check is due. `None` means now.
    due: Option<Instant>,
    /// Whether the server could not be reached for the last check.
    was_offline: bool,
    /// The setting for automatic checks, as of the last change.
    is_automatic: bool,
    /// Waits for the next automatic check.
    waiting: Option<Task<()>>,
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
    let network = services(cx).network.clone();
    let updates = cx.new(|cx| {
        cx.observe(&settings, |this: &mut Updates, _, cx| {
            this.follow_channel(cx);
            this.follow_switch(cx);
        })
        .detach();
        cx.subscribe(&network, |this, _, _: &Back, cx| this.reconnected(cx))
            .detach();
        Updates {
            with_previews: wants_previews(cx),
            ..Default::default()
        }
    });
    cx.set_global(Installed(updates.clone()));
    // Timers do not advance while the computer sleeps.
    cx.on_system_wake(|cx| self::updates(cx).update(cx, Updates::keep_checking))
        .detach();
    if Home::here().is_some_and(Home::has_failed) {
        log::error!("the new version could not be installed");
        cx.defer(|cx| {
            let failed = Toast::new(text::not_updated()).description(text::not_updated_text());
            toast(cx, failed.tone(ToastTone::Error));
        });
    }
    updates.update(cx, Updates::follow_switch);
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

    /// Time of the check that the stage is the result of.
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

    /// Starts or stops the automatic checks if the setting has changed.
    fn follow_switch(&mut self, cx: &mut Context<Self>) {
        let is_automatic = services(cx).settings.read(cx).system.check_updates;
        if self.is_automatic != is_automatic {
            self.is_automatic = is_automatic;
            self.keep_checking(cx);
        }
    }

    fn reconnected(&mut self, cx: &mut Context<Self>) {
        if self.was_offline {
            self.due = None;
        }
        self.keep_checking(cx);
    }

    /// Checks for a new version now if that is due, otherwise once it is. Stops
    /// after a new version was found.
    fn keep_checking(&mut self, cx: &mut Context<Self>) {
        self.waiting = None;
        let known = match self.stage {
            Stage::Unasked | Stage::Failed(_) => None,
            Stage::Nowhere | Stage::Newest => Some(self.stage.clone()),
            _ => return,
        };
        if !self.is_automatic {
            return;
        }
        let now = cx.background_executor().now();
        let rest = self.due.map(|due| due.saturating_duration_since(now));
        let Some(rest) = rest.filter(|rest| !rest.is_zero()) else {
            return self.ask(known, cx);
        };
        self.waiting = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(rest).await;
            let _ = this.update(cx, Self::keep_checking);
        }));
    }

    /// Looks for a new version.
    pub fn check(&mut self, cx: &mut Context<Self>) {
        self.ask(None, cx);
    }

    /// Looks for a new version. If that fails, the stage goes back to `known`, or
    /// shows the error if there is none.
    fn ask(&mut self, known: Option<Stage>, cx: &mut Context<Self>) {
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
            let answer = answer.await;
            let was_offline = matches!(answer, Err(Trouble::Offline));
            let known = known.filter(|_| answer.is_err());
            let is_result = known.is_none();
            let stage = known.unwrap_or_else(|| match answer {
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
            });
            let _ = this.update(cx, |this, cx| {
                let pause = if was_offline { AGAIN } else { EVERY };
                this.due = Some(cx.background_executor().now() + pause);
                this.was_offline = was_offline;
                if is_result {
                    this.asked_at = Some(days::stamp());
                }
                this.show(stage, cx);
                this.keep_checking(cx);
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

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui::TestAppContext;

    use super::*;
    use crate::dev::{Pretend, Releases};
    use crate::made_up::{self, World};

    const HOUR: Duration = Duration::from_secs(60 * 60);
    /// Longer than a simulated check takes.
    const CHECK: Duration = Duration::from_secs(2);

    fn publish(releases: Releases, cx: &mut TestAppContext) {
        cx.update(|cx| cx.default_global::<Pretend>().releases = Some(releases));
    }

    /// Starts the program, and counts the checks after the first one.
    fn start(releases: Releases, cx: &mut TestAppContext) -> (World, Rc<Cell<usize>>) {
        publish(releases, cx);
        let world = made_up::start(cx);
        pass(CHECK, cx);
        let checks = Rc::new(Cell::new(0));
        let count = checks.clone();
        cx.update(|cx| {
            cx.observe(&updates(cx), move |updates, cx| {
                let is_asking = matches!(updates.read(cx).stage, Stage::Asking);
                count.set(count.get() + usize::from(is_asking));
            })
            .detach();
        });
        (world, checks)
    }

    fn pass(time: Duration, cx: &mut TestAppContext) {
        cx.executor().advance_clock(time);
        cx.run_until_parked();
    }

    fn stage(cx: &mut TestAppContext) -> Stage {
        cx.read(|cx| updates(cx).read(cx).stage.clone())
    }

    #[gpui::test]
    fn a_new_version_is_found_while_the_program_runs(cx: &mut TestAppContext) {
        let (_world, checks) = start(Releases::Newest, cx);
        assert!(matches!(stage(cx), Stage::Newest));
        publish(Releases::New, cx);
        pass(5 * HOUR, cx);
        assert_eq!(checks.get(), 0);
        pass(HOUR, cx);
        pass(CHECK, cx);
        assert!(matches!(stage(cx), Stage::New(..)));

        publish(Releases::Unreachable, cx);
        pass(12 * HOUR, cx);
        assert_eq!(checks.get(), 1);
        assert!(matches!(stage(cx), Stage::New(..)));
    }

    #[gpui::test]
    fn a_check_without_a_network_is_repeated(cx: &mut TestAppContext) {
        let (_world, checks) = start(Releases::Unreachable, cx);
        assert!(matches!(stage(cx), Stage::Failed(Trouble::Offline)));
        publish(Releases::Newest, cx);
        let network = cx.read(|cx| services(cx).network.clone());
        network.update(cx, |_, cx| cx.emit(Back));
        pass(CHECK, cx);
        assert!(matches!(stage(cx), Stage::Newest));
        // Nothing has failed since.
        network.update(cx, |_, cx| cx.emit(Back));
        pass(CHECK, cx);
        assert_eq!(checks.get(), 1);

        publish(Releases::Unreachable, cx);
        pass(6 * HOUR, cx);
        pass(CHECK, cx);
        assert_eq!(checks.get(), 2);
        assert!(matches!(stage(cx), Stage::Newest));
        publish(Releases::New, cx);
        pass(AGAIN, cx);
        pass(CHECK, cx);
        assert!(matches!(stage(cx), Stage::New(..)));
    }

    #[gpui::test]
    fn the_setting_applies_at_once(cx: &mut TestAppContext) {
        let (_world, checks) = start(Releases::Newest, cx);
        let turn = |is_on, cx: &mut TestAppContext| {
            cx.update(|cx| settings::change(cx, |it| it.system.check_updates = is_on));
            made_up::until(cx, "the setting", |cx| {
                updates(cx).read(cx).is_automatic == is_on
            });
        };
        turn(false, cx);
        publish(Releases::New, cx);
        pass(12 * HOUR, cx);
        assert_eq!(checks.get(), 0);
        turn(true, cx);
        pass(CHECK, cx);
        assert!(matches!(stage(cx), Stage::New(..)));
    }
}
