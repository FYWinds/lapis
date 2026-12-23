//! What a development build has of its own: made-up data, and what the
//! development panel can change about the app.

mod account;
mod desktop;
mod looks;
mod machine;
mod playback;
pub mod seams;

use std::sync::Arc;

use gpui::{App, Global, Window};
use lapis_devtools::Choice;
use lapis_fixtures::{FakeBackend, Scene};
use lapis_model::Track;
use lapis_player::queue::Entry;
use lapis_store::Settings;

use crate::engine::{Change, Source, setup::Home};
use crate::services::{self, Services, services};
use crate::shell::{navigator, route::Route};
use crate::song_list;

/// How a value is remembered and what the panel calls it.
type Named<T> = (T, &'static str, &'static str);

const MADE_UP: &str = "made-up";
const OFF_AND_ON: [Named<bool>; 2] = [(false, "off", "关"), (true, "on", "开")];

/// The service, unless this build is told to make everything up: by
/// `LAPIS_DEV_DATA`, or else in the development panel. `quiet` there is the
/// service without the sound, with its files in `LAPIS_DEV_DIR`.
pub fn source() -> Source {
    let wanted = std::env::var("LAPIS_DEV_DATA").ok();
    let wanted = wanted.or_else(|| lapis_devtools::saved_choice("data"));
    let dir = std::env::var_os("LAPIS_DEV_DIR").map(std::path::PathBuf::from);
    match (wanted.as_deref(), &dir) {
        (Some(MADE_UP), _) => {}
        (Some("quiet"), Some(dir)) => return Source::Quiet(dir.join("lapis-quiet")),
        _ => return Source::Service,
    }
    let backend = Arc::<FakeBackend>::default();
    // For what is only seen before anything was kept.
    if let Ok(scene) = std::env::var("LAPIS_DEV_SCENE")
        && let Some((scene, ..)) = Scene::ALL.iter().find(|it| it.1 == scene)
    {
        backend.set_scene(*scene);
    }
    // A portable copy has it where it has everything.
    let portable = Home::here().and_then(Home::data);
    let dir =
        portable.unwrap_or_else(|| dir.unwrap_or_else(std::env::temp_dir).join("lapis-made-up"));
    Source::MadeUp { backend, dir }
}

/// The tools, without anything to change.
pub fn install(cx: &mut App) {
    // Source locations reported by the pick tool are relative to the workspace.
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate is two levels down");
    lapis_devtools::init(
        cx,
        lapis_devtools::AppInfo {
            app: format!("lapis {} (devtools)", env!("CARGO_PKG_VERSION")),
            source_root: workspace.display().to_string(),
        },
    );
}

pub fn init(source: &Source, cx: &mut App) {
    install(cx);
    lapis_devtools::set_report(cx, Box::new(report));
    lapis_devtools::set_open(cx, |page, cx| {
        let route = Route::from_id(page);
        route.map(|route| navigator::go(route, cx)).is_some()
    });

    looks::offer_pace(cx);
    let is_made_up = matches!(source, Source::MadeUp { .. });
    lapis_devtools::offer(
        cx,
        Choice::of(
            "data",
            "数据从哪里来",
            &[(false, "service", "网易云音乐"), (true, MADE_UP, "假数据")],
            move |cx| {
                let chosen = lapis_devtools::chosen("data", cx);
                chosen.map_or(is_made_up, |chosen| chosen == MADE_UP)
            },
            |_, _| {},
        )
        .note("下次启动时生效。假数据不联网、不出声，存在单独的临时目录里"),
    );
    if let Source::MadeUp { backend, .. } = source {
        lapis_ui::clipboard::pretend(cx);
        cx.set_global(MadeUp(backend.clone()));
        offer_scenes(cx);
        account::offer(cx);
        playback::offer_made_up(cx);
        machine::offer_made_up(cx);
    }
    playback::offer(cx);
    machine::offer(cx);
    looks::offer(cx);
    desktop::offer(cx);
}

/// Offers a setting: where it is, and a value for each option.
fn setting<T: Copy + PartialEq + 'static>(
    id: &'static str,
    title: &'static str,
    values: &[Named<T>],
    place: fn(&mut Settings) -> &mut T,
    cx: &mut App,
) {
    let first = values[0].0;
    let choice = Choice::of(
        id,
        title,
        values,
        move |cx| {
            if !has_services(cx) {
                return first;
            }
            let mut settings = Settings::clone(services(cx).settings.read(cx));
            *place(&mut settings)
        },
        move |value, cx| {
            if has_services(cx) {
                crate::settings::change(cx, |settings| *place(settings) = value);
            }
        },
    );
    lapis_devtools::offer(cx, choice.note("改的是设置里的那一项"));
}

/// Offers something that happens when it is chosen, once the services are
/// there.
fn deeds<T: Copy + 'static>(
    id: &'static str,
    title: &'static str,
    note: &'static str,
    deeds: &[Named<T>],
    run: impl Fn(T, &mut App) + 'static,
    cx: &mut App,
) {
    let run = move |deed, cx: &mut App| {
        if has_services(cx) {
            run(deed, cx);
        }
    };
    lapis_devtools::offer(cx, Choice::deeds(id, title, deeds, run).note(note));
}

/// The service that makes everything up, while it is that one.
struct MadeUp(Arc<FakeBackend>);

impl Global for MadeUp {}

fn made_up(cx: &App) -> &FakeBackend {
    &cx.global::<MadeUp>().0
}

/// They only come with the main window.
fn has_services(cx: &App) -> bool {
    cx.has_global::<Services>()
}

fn offer_scenes(cx: &mut App) {
    let choose = |scene, cx: &mut App| {
        let before = made_up(cx).me();
        made_up(cx).set_scene(scene);
        if !has_services(cx) {
            return;
        }
        match made_up(cx).me() {
            now if now == before => {
                services::reload(cx);
                navigator::restart(None, cx);
            }
            Some(account) => crate::app::session::change(Change::SignedIn(account), cx),
            None => crate::app::session::change(Change::Ended(Default::default()), cx),
        }
    };
    let choice = Choice::of(
        "scene",
        "假数据",
        &Scene::ALL,
        |cx| made_up(cx).scene(),
        choose,
    );
    let note = "编造的服务怎么回答。切换后重新打开当前页面";
    lapis_devtools::offer(cx, choice.note(note));
}

/// What a script that works the window wants to know about it.
fn report(window: &mut Window, cx: &mut App) -> String {
    if !has_services(cx) {
        return "starting".to_owned();
    }
    let gpu = window.gpu_specs();
    let services = services(cx);
    let playback = services.playback.read(cx);
    let snapshot = playback.snapshot();
    let queue = &snapshot.queue;
    let name = |track: Track| match track {
        Track::Song(id) => match services.songs.read(cx).song(id) {
            Some(song) => song.title.to_string(),
            None => id.to_string(),
        },
        other => format!("{other:?}"),
    };
    let names = |tracks: &mut dyn Iterator<Item = Entry<'_>>| {
        let names: Vec<_> = tracks.take(4).map(|entry| name(entry.track)).collect();
        names.join("、")
    };
    let position = services.engine.player().position();
    let settings = services.settings.read(cx);
    let downloads = services.engine.downloads().state();
    format!(
        "gpu={}\ntrack={} state={:?} at={:.1} mode={:?}/{:?} heart={} roam={}/{}\n\
         line={} [{}]\nlist={} [{}]\nvolume={}/{} speed={} timer={:?} room={:?} offline={} drawn={}\nclipboard={:?}\n\
         downloads={} jobs={:?} held={}\nsound={:?}\noutput={:?}\nwindow={:?} at={:?} pixels={}\n{}\n{}",
        gpu.map_or_else(|| "none".to_owned(), |gpu| gpu.device_name),
        playback.track().map(name).unwrap_or_default(),
        snapshot.state,
        position.at.as_secs_f32(),
        playback.mode(),
        queue.mode(),
        queue.heartbeat().is_some(),
        queue.is_roaming(),
        queue.roam().repeats(),
        queue.line().count(),
        names(&mut queue.line()),
        queue.upcoming().count(),
        names(&mut queue.upcoming()),
        settings.remembered.volume,
        settings.remembered.muted,
        snapshot.speed,
        snapshot.timer,
        lapis_ui::PageRoom::get(cx),
        services.network.read(cx).is_offline(),
        lapis_devtools::drawn(cx),
        lapis_ui::clipboard::read(cx),
        downloads.files().len(),
        downloads
            .jobs
            .iter()
            .map(|job| &job.state)
            .collect::<Vec<_>>(),
        downloads.held,
        snapshot.settings,
        snapshot.output.as_ref().map(|output| &output.name),
        window.viewport_size(),
        window.bounds(),
        window.scale_factor(),
        song_list::report(cx),
        crate::desktop::lyrics::report(cx),
    )
}
