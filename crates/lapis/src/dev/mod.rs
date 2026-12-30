//! Features of development builds: mock data, and the options in the
//! development panel.

mod account;
mod desktop;
mod looks;
mod machine;
mod playback;
pub mod seams;

#[cfg(test)]
pub use machine::{Pretend, Releases};

use std::sync::Arc;

use gpui::{App, Global, Window};
use lapis_devtools::Choice;
use lapis_fixtures::{FakeBackend, Scene};
use lapis_model::{Artwork, Track, UserId, UserRef};
use lapis_player::queue::Entry;
use lapis_store::Settings;

use crate::engine::{Change, Source, setup::Home};
use crate::messages::{self, Tab};
use crate::services::{self, Services, services};
use crate::shell::{navigator, route::Route};
use crate::song_list;

/// A value, the ID it is saved under, and its label in the panel.
type Named<T> = (T, &'static str, &'static str);

const MADE_UP: &str = "made-up";
const OFF_AND_ON: [Named<bool>; 2] = [(false, "off", "关"), (true, "on", "开")];

/// The data source, chosen with `LAPIS_DEV_DATA` or else in the development
/// panel. The default is the real service. `quiet` is the real service without
/// sound, with its files in `LAPIS_DEV_DIR`.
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
    // For states that only appear before anything has been saved.
    if let Ok(scene) = std::env::var("LAPIS_DEV_SCENE")
        && let Some((scene, ..)) = Scene::ALL.iter().find(|it| it.1 == scene)
    {
        backend.set_scene(*scene);
    }
    // A portable copy keeps the mock data in its own data directory.
    let portable = Home::here().and_then(Home::data);
    let dir =
        portable.unwrap_or_else(|| dir.unwrap_or_else(std::env::temp_dir).join("lapis-made-up"));
    Source::MadeUp { backend, dir }
}

/// Installs the development tools without any options.
pub fn install(cx: &mut App) {
    // Source locations reported by the pick tool are relative to the workspace.
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate is two levels below the workspace");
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
        let tab = match page {
            "messages" => Tab::Private,
            "messages/replies" => Tab::Replies,
            "messages/mentions" => Tab::Mentions,
            "messages/notices" => Tab::Notices,
            _ => {
                // The conversation with the user of this ID.
                let user = page.strip_prefix("messages/").map(str::parse);
                if let Some(Ok(id)) = user {
                    let user = UserRef {
                        id: UserId(id),
                        name: page.into(),
                        avatar: Artwork::None,
                    };
                    messages::talk_to(user, cx);
                    return true;
                }
                let route = Route::from_id(page);
                return route.map(|route| navigator::go(route, cx)).is_some();
            }
        };
        messages::show(tab, cx);
        true
    });

    looks::offer_pace(cx);
    let is_made_up = matches!(source, Source::MadeUp { .. });
    lapis_devtools::offer(
        cx,
        Choice::of(
            "data",
            "数据来源",
            &[
                (false, "service", "网易云音乐"),
                (true, MADE_UP, "模拟数据"),
            ],
            move |cx| {
                let chosen = lapis_devtools::chosen("data", cx);
                chosen.map_or(is_made_up, |chosen| chosen == MADE_UP)
            },
            |_, _| {},
        )
        .note("下次启动时生效。使用模拟数据时不联网、不播放声音，数据保存在单独的临时目录中"),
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

/// Offers a setting. `place` is the field, `values` are the options.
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
    lapis_devtools::offer(cx, choice.note("会修改设置中的对应选项"));
}

/// Offers actions that run when they are chosen. They do nothing until the
/// services exist.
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

/// The mock service. Only set if it is in use.
struct MadeUp(Arc<FakeBackend>);

impl Global for MadeUp {}

fn made_up(cx: &App) -> &FakeBackend {
    &cx.global::<MadeUp>().0
}

/// The services do not exist until the main window has started the engine.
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
        "模拟场景",
        &Scene::ALL,
        |cx| made_up(cx).scene(),
        choose,
    );
    let note = "模拟服务返回的结果。切换后会重新打开当前页面";
    lapis_devtools::offer(cx, choice.note(note));
}

/// The current state as text, for scripts that control the window.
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
        "gpu={}\ntrack={} state={:?} for={:?} at={:.1} mode={:?}/{:?} heart={} roam={}/{}\n\
         line={} [{}]\nlist={} [{}]\nvolume={}/{} speed={} timer={:?} room={:?} offline={} drawn={}\nclipboard={:?}\n\
         downloads={} jobs={:?} held={}\nsound={:?}\noutput={:?}\nwindow={:?} at={:?} pixels={}\n{}\n{}",
        gpu.map_or_else(|| "none".to_owned(), |gpu| gpu.device_name),
        playback.track().map(name).unwrap_or_default(),
        snapshot.state,
        snapshot.makes_way_for.as_ref().map(|program| &program.name),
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
