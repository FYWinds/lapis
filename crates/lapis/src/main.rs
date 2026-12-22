#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod account;
mod arrangement;
mod artwork;
mod asked;
#[allow(dead_code, reason = "the pages that need all of it are not built yet")]
mod cards;
mod collection;
mod comments;
mod controls;
mod days;
mod desktop;
mod dialogs;
mod engine;
mod episode_view;
mod episodes;
#[cfg(any(test, feature = "devtools"))]
mod fixtures;
mod introduction;
mod keys;
mod library;
mod listened;
mod login;
mod logs;
#[allow(dead_code, reason = "comes with the full page")]
mod lyrics;
#[cfg(all(test, feature = "devtools"))]
mod made_up;
mod main_window;
mod navigator;
mod network;
mod now;
mod now_bar;
mod onboarding;
mod outside;
mod pages;
mod people;
mod playback;
mod player;
mod qr_code;
mod queue_pane;
mod roaming;
mod route;
mod search;
mod services;
mod settings;
mod shell;
mod side_panel;
mod sidebar;
mod song_actions;
mod song_list;
#[allow(dead_code, reason = "the pages that need all of it are not built yet")]
mod song_marks;
#[allow(dead_code, reason = "the pages that need all of it are not built yet")]
mod song_rows;
mod songs;
mod switch;
mod tag_picker;
#[cfg(all(test, feature = "devtools"))]
mod testing;
#[allow(dead_code, reason = "the pages that need all of it are not built yet")]
mod things;
mod thumbs;
mod top_bar;
mod track_menu;
mod transport;
mod updates;
mod words;

use std::{cell::Cell, rc::Rc, sync::Arc};

use async_channel::Receiver;
use gpui::{
    App, AppContext as _, TitlebarOptions, WindowBounds, WindowHandle, WindowOptions, px, size,
};
use gpui_base::Root;

use engine::{Engine, Ground, Source, Taken, instance};
use main_window::MainWindow;
use route::Route;

fn main() {
    let source = source();
    let ground = match Ground::take(&source) {
        Ok(Taken::Ours(ground)) => Arc::new(ground),
        Ok(Taken::Running(dir)) => {
            if !instance::call(&dir) {
                instance::complain(
                    "lapis 已经开着，但没有回应。在任务管理器里结束它，再打开一次。",
                );
            }
            return;
        }
        Err(error) => {
            instance::complain(&format!(
                "没能打开存放数据的文件夹，所以启动不了。\n\n{error}"
            ));
            return;
        }
    };
    logs::start(ground.dir());
    let (ring, rings) = async_channel::unbounded();
    let answering = instance::answer(ground.dir(), move || {
        // Fails only when the program is about to end.
        let _ = ring.try_send(());
    });
    if let Err(error) = answering {
        log::error!("a second start will not find this window: {error}");
    }

    let engine = Rc::new(Cell::new(None));
    let left = engine.clone();
    gpui_platform::application()
        .with_assets(lapis_ui::Assets)
        .run(move |cx: &mut App| {
            // Closing takes longer than anything may take in there, so it
            // happens below, when the window is gone.
            cx.on_app_quit(move |cx| {
                left.set(services::engine(cx));
                async {}
            })
            .detach();
            start(ground, source, rings, cx);
        });
    if let Some(engine) = engine.take() {
        Engine::close(engine);
    }
    logs::finish();
}

fn start(ground: Arc<Ground>, source: Source, rings: Receiver<()>, cx: &mut App) {
    let settings = ground.preferences().get();
    let looks = services::looks(&settings.appearance);
    let is_hidden = desktop::starts_hidden(&settings);
    lapis_ui::init(cx, looks);
    install_experiments(cx);
    keys::bind(settings, cx);
    #[cfg(feature = "devtools")]
    offer_choices(&source, cx);

    desktop::identify(cx);
    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();

    let (route, bounds) = startup(&source, cx);
    let options = WindowOptions {
        window_bounds: Some(bounds),
        window_min_size: Some(size(px(960.), px(600.))),
        show: !is_hidden,
        // The shell draws the title bar.
        titlebar: Some(TitlebarOptions {
            title: Some("lapis".into()),
            appears_transparent: true,
            ..Default::default()
        }),
        ..Default::default()
    };
    #[cfg(feature = "devtools")]
    let options = lapis_devtools::window_options(options, cx);
    let window = cx.open_window(options, move |window, cx| {
        lapis_ui::prepare_window(window, cx);
        #[cfg(feature = "devtools")]
        lapis_devtools::attach_main_window(window, cx);
        desktop::attach(window, cx);
        window
            .observe_window_appearance(|_, cx| lapis_ui::system_appearance_changed(cx))
            .detach();
        let main = cx.new(|cx| MainWindow::new(ground, source, route, window, cx));
        cx.new(|cx| Root::new(main, window, cx))
    });
    // Dropping the task would cancel opening the window.
    cx.spawn(async move |cx| {
        let _window: WindowHandle<Root> = window.await.expect("the main window opens");
        while rings.recv().await.is_ok() {
            // It may be hidden.
            cx.update(|cx| desktop::show_main(cx));
        }
    })
    .detach();
}

/// The service, unless a development build is told to make everything up: by
/// `LAPIS_DEV_DATA`, or else in the development panel. `quiet` there is the
/// service without the sound, with its files in `LAPIS_DEV_DIR`.
#[cfg(feature = "devtools")]
fn source() -> Source {
    let wanted = std::env::var("LAPIS_DEV_DATA").ok();
    let wanted = wanted.or_else(|| lapis_devtools::saved_choice("data"));
    let dir = std::env::var_os("LAPIS_DEV_DIR").map(std::path::PathBuf::from);
    match (wanted.as_deref(), &dir) {
        (Some(MADE_UP), _) => {}
        (Some("quiet"), Some(dir)) => return Source::Quiet(dir.join("lapis-quiet")),
        _ => return Source::Service,
    }
    let backend = Arc::<fixtures::FakeBackend>::default();
    fixtures::set_past(true);
    // For what is only seen before anything was kept.
    if let Ok(scene) = std::env::var("LAPIS_DEV_SCENE")
        && let Some((scene, ..)) = fixtures::Scene::ALL.iter().find(|it| it.1 == scene)
    {
        backend.set_scene(*scene);
    }
    Source::MadeUp {
        backend,
        dir: dir.unwrap_or_else(std::env::temp_dir).join("lapis-made-up"),
    }
}

#[cfg(not(feature = "devtools"))]
fn source() -> Source {
    Source::Service
}

#[cfg(feature = "devtools")]
const MADE_UP: &str = "made-up";

#[cfg(feature = "devtools")]
fn install_experiments(cx: &mut App) {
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

/// What the development panel can change about the app.
#[cfg(feature = "devtools")]
fn offer_choices(source: &Source, cx: &mut App) {
    use lapis_devtools::Choice;

    offer_paces(cx);
    let is_made_up = matches!(source, Source::MadeUp { .. });
    lapis_devtools::offer(
        cx,
        Choice {
            id: "data",
            title: "数据从哪里来",
            note: "下次启动时生效。假数据不联网、不出声，存在单独的临时目录里",
            options: vec![("service", "网易云音乐"), (MADE_UP, "假数据")],
            current: Box::new(move |_| {
                let saved = lapis_devtools::saved_choice("data");
                saved.map_or(is_made_up, |saved| saved == MADE_UP).into()
            }),
            choose: Rc::new(|_, _| {}),
        },
    );
    if let Source::MadeUp { backend, .. } = source {
        lapis_ui::clipboard::pretend(cx);
        offer_scenes(backend.clone(), cx);
        offer_verses(backend.clone(), cx);
        offer_places(cx);
        offer_looks(cx);
        offer_mini(cx);
        offer_sessions(backend, cx);
        offer_listened(cx);
        offer_outputs(backend, cx);
        offer_trials(backend, cx);
        offer_first_start(cx);
        fixtures::offer_made_up(backend, cx);
    }
    offer_tracks(cx);
    fixtures::offer(cx);
    desktop::lyrics::dev::offer(cx);
    lapis_devtools::set_report(cx, Box::new(report));
    lapis_devtools::set_open(cx, |page, cx| {
        let route = Route::from_id(page);
        route.map(|route| navigator::go(route, cx)).is_some()
    });
    lapis_devtools::offer(
        cx,
        Choice {
            id: "home",
            title: "首页的样子",
            note: "改的是设置里的那一项",
            options: vec![("covers", "封面"), ("today", "今天"), ("shelves", "货架")],
            current: Box::new(|cx| {
                if !services::are_installed(cx) {
                    return 0;
                }
                let home = services::services(cx).settings.read(cx).appearance.home;
                HOMES.iter().position(|it| *it == home).unwrap_or(0)
            }),
            choose: Rc::new(|index, cx| {
                if services::are_installed(cx) {
                    let preferences = services::services(cx).engine.preferences();
                    preferences.update(|settings| settings.appearance.home = HOMES[index]);
                }
            }),
        },
    );
    lapis_devtools::offer(
        cx,
        Choice {
            id: "hour",
            title: "现在几点",
            note: "首页的问候和推荐跟着它变，回到首页时才换",
            options: vec![
                ("clock", "看钟"),
                ("8", "8:40"),
                ("14", "14:40"),
                ("21", "21:40"),
                ("1", "1:40"),
            ],
            current: Box::new(|_| {
                let hour = days::HOUR.load(std::sync::atomic::Ordering::Relaxed);
                HOURS.iter().position(|it| *it == hour).unwrap_or(0)
            }),
            choose: Rc::new(|index, _| {
                days::HOUR.store(HOURS[index], std::sync::atomic::Ordering::Relaxed);
            }),
        },
    );
    lapis_devtools::offer(
        cx,
        Choice {
            id: "day",
            title: "现在哪天",
            note: "页面上写的多久前跟着它变，假数据里的时间不变",
            options: vec![
                ("today", "今天"),
                ("tomorrow", "明天"),
                ("next-week", "下周"),
            ],
            current: Box::new(|_| {
                let ahead = lapis_ui::format::AHEAD.load(std::sync::atomic::Ordering::Relaxed);
                DAYS.iter().position(|it| it * DAY == ahead).unwrap_or(0)
            }),
            choose: Rc::new(|index, _| {
                lapis_ui::format::AHEAD
                    .store(DAYS[index] * DAY, std::sync::atomic::Ordering::Relaxed);
            }),
        },
    );
}

#[cfg(feature = "devtools")]
const HOMES: [lapis_store::settings::Home; 3] = {
    use lapis_store::settings::Home;
    [Home::Cover, Home::Today, Home::Shelves]
};

#[cfg(feature = "devtools")]
const HOURS: [i32; 5] = [i32::MAX, 8, 14, 21, 1];

#[cfg(feature = "devtools")]
const DAYS: [i64; 3] = [0, 1, 7];
/// In milliseconds.
#[cfg(feature = "devtools")]
const DAY: i64 = 24 * 60 * 60 * 1000;

/// What a script that works the window wants to know about it.
#[cfg(feature = "devtools")]
fn report(_: &mut gpui::Window, cx: &mut App) -> String {
    if !services::are_installed(cx) {
        return "starting".to_owned();
    }
    let services = services::services(cx);
    let playback = services.playback.read(cx);
    let snapshot = playback.snapshot();
    let queue = &snapshot.queue;
    let name = |track: lapis_model::Track| match track {
        lapis_model::Track::Song(id) => match services.songs.read(cx).song(id) {
            Some(song) => song.title.to_string(),
            None => id.to_string(),
        },
        other => format!("{other:?}"),
    };
    let names = |tracks: &mut dyn Iterator<Item = lapis_player::queue::Entry<'_>>| {
        let names: Vec<_> = tracks.take(4).map(|entry| name(entry.track)).collect();
        names.join("、")
    };
    let position = services.engine.player().position();
    let settings = services.settings.read(cx);
    let downloads = services.engine.downloads().state();
    format!(
        "track={} state={:?} at={:.1} mode={:?}/{:?} heart={} roam={}/{}\n\
         line={} [{}]\nlist={} [{}]\nvolume={}/{} speed={} timer={:?} room={:?} offline={} drawn={}\nclipboard={:?}\n\
         downloads={} jobs={:?} held={}\nsound={:?}\noutput={:?}\n{}\n{}",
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
        song_list::report(cx),
        desktop::lyrics::dev::report(cx),
    )
}

/// Starts what no page leads to yet.
#[cfg(feature = "devtools")]
fn offer_tracks(cx: &mut App) {
    use lapis_model::{EpisodeId, Origin, PodcastId, Scene, Track};
    use lapis_player::queue::{Candidate, Source};

    lapis_devtools::offer(
        cx,
        lapis_devtools::Choice {
            id: "play",
            title: "放点别的",
            note: "还没有页面能放的东西，点一下就放",
            options: vec![
                ("none", "照旧"),
                ("podcast", "播客"),
                ("roam", "私人漫游"),
                ("line", "手动加三首"),
                ("bare", "没有封面的歌"),
                ("long", "名字很长的歌"),
            ],
            current: Box::new(|_| 0),
            choose: Rc::new(|index, cx| {
                if !services::are_installed(cx) {
                    return;
                }
                let services = services::services(cx);
                let player = services.engine.player();
                let source = |origin: Origin, name: &str| Source {
                    origin,
                    name: name.into(),
                    scene: Scene::Elsewhere,
                };
                match index {
                    1 => {
                        let podcast = PodcastId(1);
                        let episodes = (10_117..=10_128).rev().map(|id| Candidate {
                            track: Track::Episode(EpisodeId(id)),
                            play: None,
                            podcast: Some(podcast),
                        });
                        let _ = player.play(
                            episodes.collect::<Vec<_>>(),
                            Some(2),
                            source(Origin::Podcast(podcast), "末班车不等人"),
                        );
                    }
                    2 => player.start_roam(services.library.read(cx).liked().collect()),
                    3 => {
                        let songs = fixtures::picks(lapis_model::SongId(100_321), 3).songs;
                        let songs: Vec<_> = songs.iter().map(Candidate::from).collect();
                        let preferences = services.engine.preferences();
                        preferences.update(|settings| {
                            settings.playback.play_next = lapis_store::settings::PlayNext::Line;
                        });
                        player.set_adding(lapis_player::queue::Adding::Line);
                        player.play_next(songs, source(Origin::Other, "手动"));
                    }
                    4 => {
                        let mut songs = fixtures::picks(lapis_model::SongId(100_321), 400).songs;
                        songs.retain(|song| song.album.artwork == lapis_model::Artwork::None);
                        let songs: Vec<_> = songs.iter().map(Candidate::from).collect();
                        let _ = player.play(songs, None, source(Origin::Other, "没有封面"));
                    }
                    5 => {
                        let mut songs = fixtures::picks(lapis_model::SongId(100_321), 400).songs;
                        songs.retain(|song| song.title.chars().count() > 20);
                        let songs: Vec<_> = songs.iter().map(Candidate::from).collect();
                        let _ = player.play(songs, None, source(Origin::Other, "名字很长"));
                    }
                    _ => {}
                }
            }),
        },
    );
}

/// How far the made-up episodes were heard.
#[cfg(feature = "devtools")]
fn offer_listened(cx: &mut App) {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use lapis_model::EpisodeId;
    use lapis_store::EpisodeProgress;

    /// Percent that was heard, the latest first.
    const SAMPLES: [(u64, u32); 10] = [
        (10_127, 42),
        (30_296, 61),
        (20_062, 18),
        (91_261, 83),
        (70_002, 50),
        (10_123, 35),
        (10_126, 100),
        (10_125, 100),
        (30_300, 100),
        (20_063, 100),
    ];
    /// The podcasts the account subscribed to, and their latest episodes.
    const LATEST: [(u64, u64); 8] = [
        (1, 128),
        (2, 64),
        (3, 301),
        (4, 212),
        (5, 47),
        (9, 1_265),
        (10, 140),
        (13, 19),
    ];
    lapis_devtools::offer(
        cx,
        lapis_devtools::Choice {
            id: "heard",
            title: "听过的播客",
            note: "写进假数据的记录，点一下就写",
            options: vec![
                ("as-is", "照旧"),
                ("some", "听到一半的几期"),
                ("one", "只有一期听到一半"),
                ("nothing", "都没听过"),
                ("everything", "都听完了"),
            ],
            current: Box::new(|_| 0),
            choose: Rc::new(|index, cx| {
                if index == 0 || !services::are_installed(cx) {
                    return;
                }
                // What the home page has of its own is heard then neither.
                fixtures::set_past(index != 3);
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |since| since.as_millis() as i64);
                let recent = LATEST.iter().flat_map(|&(podcast, last)| {
                    let first = last.saturating_sub(40).max(1);
                    (first..=last).map(move |number| (podcast * 10_000 + number, 0))
                });
                let recent = recent.filter(|(id, _)| SAMPLES.iter().all(|(it, _)| it != id));
                let episode = |id| fixtures::episode(EpisodeId(id), now);
                let states = SAMPLES.into_iter().chain(recent).zip(1..);
                let states = states.filter_map(|((id, percent), hours)| {
                    let percent = match index {
                        1 => percent,
                        2 if hours == 1 => percent,
                        4 => 100,
                        _ => 0,
                    };
                    let episode = episode(id)?;
                    let progress = (percent > 0).then(|| EpisodeProgress {
                        episode: episode.id,
                        podcast: episode.podcast.id,
                        position: episode.duration * percent / 100,
                        duration: episode.duration,
                        finished: percent == 100,
                        at: now - Duration::from_secs(hours * 3_600).as_millis() as i64,
                    });
                    Some((episode.id, progress))
                });
                let states = states.collect();
                let services = services::services(cx);
                let kept = SAMPLES.iter().filter_map(|(id, _)| episode(*id));
                drop(services.engine.profile().cache_episodes(kept.collect()));
                let listened = services.listened.clone();
                listened.update(cx, |listened, cx| listened.restore(states, cx));
            }),
        },
    );
}

#[cfg(feature = "devtools")]
fn offer_scenes(backend: Arc<fixtures::FakeBackend>, cx: &mut App) {
    use engine::Change;
    use fixtures::Scene;

    let now = backend.clone();
    lapis_devtools::offer(
        cx,
        lapis_devtools::Choice {
            id: "scene",
            title: "假数据",
            note: "编造的服务怎么回答。切换后重新打开当前页面",
            options: Scene::ALL.map(|(_, id, name)| (id, name)).to_vec(),
            current: Box::new(move |_| {
                let scene = now.scene();
                Scene::ALL.iter().position(|it| it.0 == scene).unwrap_or(0)
            }),
            choose: Rc::new(move |index, cx| {
                let before = backend.me();
                backend.set_scene(Scene::ALL[index].0);
                if !services::are_installed(cx) {
                    return;
                }
                match backend.me() {
                    now if now == before => {
                        services::reload(cx);
                        navigator::restart(None, cx);
                    }
                    Some(account) => services::change_account(Change::SignedIn(account), cx),
                    None => services::change_account(Change::Ended(Default::default()), cx),
                }
            }),
        },
    );
}

/// What there is to sing along with.
#[cfg(feature = "devtools")]
fn offer_verses(backend: Arc<fixtures::FakeBackend>, cx: &mut App) {
    use fixtures::Verses;

    let now = backend.clone();
    lapis_devtools::offer(
        cx,
        lapis_devtools::Choice {
            id: "verses",
            title: "歌词",
            note: "现在这首歌的歌词会重新去取",
            options: Verses::ALL.map(|(_, id, name)| (id, name)).to_vec(),
            current: Box::new(move |_| {
                let verses = now.verses();
                Verses::ALL
                    .iter()
                    .position(|it| it.0 == verses)
                    .unwrap_or(0)
            }),
            choose: Rc::new(move |index, cx| {
                backend.set_verses(Verses::ALL[index].0);
                if services::are_installed(cx) {
                    let lyrics = services::services(cx).lyrics.clone();
                    lyrics.update(cx, lyrics::CurrentLyrics::forget);
                }
            }),
        },
    );
}

/// Some things only happen at some places of a song.
#[cfg(feature = "devtools")]
fn offer_places(cx: &mut App) {
    const PLACES: [(&str, &str, u64); 8] = [
        ("start", "开头", 0),
        ("10", "0:10", 10),
        ("30", "0:30", 30),
        ("45", "0:45", 45),
        ("60", "1:00", 60),
        ("90", "1:30", 90),
        ("120", "2:00", 120),
        ("end", "离结尾 12 秒", u64::MAX),
    ];
    lapis_devtools::offer(
        cx,
        lapis_devtools::Choice {
            id: "place",
            title: "放到哪里",
            note: "",
            options: PLACES.map(|(id, name, _)| (id, name)).to_vec(),
            current: Box::new(|_| 0),
            choose: Rc::new(|index, cx| {
                if !services::are_installed(cx) {
                    return;
                }
                let player = services::services(cx).engine.player();
                let length = player.position().length.unwrap_or_default();
                let place = std::time::Duration::from_secs(PLACES[index].2);
                let last = length.saturating_sub(std::time::Duration::from_secs(12));
                player.seek(place.min(last));
            }),
        },
    );
}

/// A setting with a value for each option.
#[cfg(feature = "devtools")]
fn offer_setting<T: Copy + PartialEq + 'static>(
    id: &'static str,
    title: &'static str,
    values: &'static [(&'static str, &'static str, T)],
    get: fn(&lapis_store::Settings) -> T,
    set: fn(&mut lapis_store::Settings, T),
    cx: &mut App,
) {
    lapis_devtools::offer(
        cx,
        lapis_devtools::Choice {
            id,
            title,
            note: "改的是设置里的那一项",
            options: values.iter().map(|(id, name, _)| (*id, *name)).collect(),
            current: Box::new(move |cx| {
                if !services::are_installed(cx) {
                    return 0;
                }
                let now = get(services::services(cx).settings.read(cx));
                values.iter().position(|it| it.2 == now).unwrap_or(0)
            }),
            choose: Rc::new(move |index, cx| {
                if services::are_installed(cx) {
                    let preferences = services::services(cx).engine.preferences();
                    preferences.update(|settings| set(settings, values[index].2));
                }
            }),
        },
    );
}

/// What is only seen once, or from the settings.
#[cfg(feature = "devtools")]
fn offer_first_start(cx: &mut App) {
    lapis_devtools::offer(
        cx,
        lapis_devtools::Choice {
            id: "first-start",
            title: "首次启动",
            note: "和设置里的是同一个",
            options: vec![("none", "照旧"), ("again", "重新走一遍")],
            current: Box::new(|cx| onboarding::is_open(cx).into()),
            choose: Rc::new(|index, cx| {
                if index == 1 && services::are_installed(cx) {
                    onboarding::open_again(cx);
                }
            }),
        },
    );
}

/// The mini player, in each of its shapes.
#[cfg(feature = "devtools")]
fn offer_mini(cx: &mut App) {
    use lapis_store::settings::MiniView;

    lapis_devtools::offer(
        cx,
        lapis_devtools::Choice {
            id: "mini",
            title: "迷你播放器",
            note: "点一下就打开，或换成这个样子",
            options: vec![
                ("none", "照旧"),
                ("bar", "一条"),
                ("cover", "封面"),
                ("lyrics", "封面和歌词"),
                ("queue", "封面和队列"),
            ],
            current: Box::new(|_| 0),
            choose: Rc::new(|index, cx| {
                let view = index.checked_sub(1).and_then(|at| MiniView::ALL.get(at));
                if let Some(view) = view.filter(|_| services::are_installed(cx)) {
                    desktop::mini::open(*view, cx);
                }
            }),
        },
    );
}

/// How the full page and the lyrics look.
#[cfg(feature = "devtools")]
fn offer_looks(cx: &mut App) {
    use lapis_store::settings::{Backdrop, LyricFont, PageStyle};
    offer_setting(
        "page-style",
        "播放页样式",
        &[
            ("split", "分栏", PageStyle::Split),
            ("lyrics", "歌词为主", PageStyle::Lyrics),
            ("cover", "封面铺满", PageStyle::Cover),
        ],
        |settings| settings.now_playing.style,
        |settings, style| settings.now_playing.style = style,
        cx,
    );
    offer_setting(
        "backdrop",
        "流动背景",
        &[
            ("clouds", "云雾", Backdrop::Clouds),
            ("mesh", "网格", Backdrop::Mesh),
        ],
        |settings| settings.now_playing.backdrop,
        |settings, backdrop| settings.now_playing.backdrop = backdrop,
        cx,
    );
    offer_setting(
        "lyric-font",
        "歌词字体",
        &[
            ("interface", "跟界面一样", LyricFont::Interface),
            ("song", "宋体", LyricFont::Song),
            ("kai", "楷体", LyricFont::Kai),
            ("fangsong", "仿宋", LyricFont::FangSong),
            ("dengxian", "等线", LyricFont::DengXian),
        ],
        |settings| settings.lyrics.font,
        |settings, font| settings.lyrics.font = font,
        cx,
    );
    offer_setting(
        "word-by-word",
        "逐字跟唱",
        &[("on", "开", true), ("off", "关", false)],
        |settings| settings.lyrics.word_by_word,
        |settings, on| settings.lyrics.word_by_word = on,
        cx,
    );
}

/// What moves is hard to judge at its own pace.
#[cfg(feature = "devtools")]
fn offer_paces(cx: &mut App) {
    const PACES: [(&str, &str, u32); 3] = [
        ("normal", "原速", 1),
        ("slow", "慢 8 倍", 8),
        ("slower", "慢 20 倍", 20),
    ];
    let pace = Rc::new(Cell::new(0));
    let now = pace.clone();
    lapis_devtools::offer(
        cx,
        lapis_devtools::Choice {
            id: "pace",
            title: "动画快慢",
            note: "所有动画一起变慢，好看清中间的样子",
            options: PACES.map(|(id, name, _)| (id, name)).to_vec(),
            current: Box::new(move |_| now.get()),
            choose: Rc::new(move |index, _| {
                pace.set(index);
                lapis_ui::motion::set_pace(PACES[index].2);
            }),
        },
    );
}

/// Whether the headphones are there.
#[cfg(feature = "devtools")]
fn offer_outputs(backend: &fixtures::FakeBackend, cx: &mut App) {
    let (now, then) = (backend.silence(), backend.silence());
    lapis_devtools::offer(
        cx,
        lapis_devtools::Choice {
            id: "headphones",
            title: "假的耳机",
            note: "",
            options: vec![("plugged", "接着"), ("unplugged", "拔掉")],
            current: Box::new(move |_| now.is_unplugged().into()),
            choose: Rc::new(move |index, _| then.set_unplugged(index == 1)),
        },
    );
}

/// Who scans the code to sign in, and how it ends.
#[cfg(feature = "devtools")]
fn offer_sessions(backend: &Arc<fixtures::FakeBackend>, cx: &mut App) {
    use engine::Change;
    use fixtures::{Phone, PictureLine, Signer, Traffic, ways_to_end};
    use lapis_devtools::Choice;
    use lapis_model::Membership;
    use lapis_store::settings::Motion;

    let (now, then) = (backend.clone(), backend.clone());
    lapis_devtools::offer(
        cx,
        Choice {
            id: "phone",
            title: "登录时手机怎么做",
            note: "从下一张二维码开始",
            options: Phone::ALL.map(|(_, id, name)| (id, name)).to_vec(),
            current: Box::new(move |_| {
                let phone = now.phone();
                Phone::ALL.iter().position(|it| it.0 == phone).unwrap_or(0)
            }),
            choose: Rc::new(move |index, _| then.set_phone(Phone::ALL[index].0)),
        },
    );
    let (now, then) = (backend.clone(), backend.clone());
    lapis_devtools::offer(
        cx,
        Choice {
            id: "traffic",
            title: "下载、上传和云盘",
            note: "从下一次开始",
            options: Traffic::ALL.map(|(_, id, name)| (id, name)).to_vec(),
            current: Box::new(move |_| {
                let traffic = now.traffic();
                let mut all = Traffic::ALL.iter();
                all.position(|it| it.0 == traffic).unwrap_or(0)
            }),
            choose: Rc::new(move |index, _| then.set_traffic(Traffic::ALL[index].0)),
        },
    );
    let (now, then) = (backend.clone(), backend.clone());
    lapis_devtools::offer(
        cx,
        Choice {
            id: "pictures",
            title: "图片从网上来",
            note: "从下一张开始。磁盘里已有的照样有，要先在设置里清缓存",
            options: PictureLine::ALL.map(|(_, id, name)| (id, name)).to_vec(),
            current: Box::new(move |_| {
                let line = now.picture_line();
                let mut all = PictureLine::ALL.iter();
                all.position(|it| it.0 == line).unwrap_or(0)
            }),
            choose: Rc::new(move |index, _| then.set_picture_line(PictureLine::ALL[index].0)),
        },
    );
    let (now, then) = (backend.clone(), backend.clone());
    const LEVELS: [Membership; 3] = [Membership::None, Membership::Vip, Membership::Svip];
    lapis_devtools::offer(
        cx,
        Choice {
            id: "membership",
            title: "账号的会员",
            note: "",
            options: vec![("none", "不是会员"), ("vip", "VIP"), ("svip", "SVIP")],
            current: Box::new(move |_| {
                let level = now.me().map_or(Membership::Vip, |me| me.membership);
                LEVELS.iter().position(|it| *it == level).unwrap_or(0)
            }),
            choose: Rc::new(move |index, cx| {
                then.set_membership(LEVELS[index]);
                if let (true, Some(account)) = (services::are_installed(cx), then.me()) {
                    services::change_account(Change::Refreshed(account), cx);
                }
            }),
        },
    );
    let then = backend.clone();
    lapis_devtools::offer(
        cx,
        Choice {
            id: "session",
            title: "登录失效",
            note: "点一下就发生",
            options: std::iter::once(("lasts", "没有失效"))
                .chain(ways_to_end().map(|(id, name, _)| (id, name)))
                .collect(),
            current: Box::new(|_| 0),
            choose: Rc::new(move |index, _| {
                let way = index
                    .checked_sub(1)
                    .and_then(|at| ways_to_end().into_iter().nth(at));
                if let Some((.., end)) = way {
                    then.end_session(end);
                }
            }),
        },
    );
    let (now, then) = (backend.clone(), backend.clone());
    lapis_devtools::offer(
        cx,
        Choice {
            id: "sign-out",
            title: "退出登录时",
            note: "",
            options: vec![("clean", "清掉保存的登录"), ("stays", "清不掉")],
            current: Box::new(move |_| now.session_stays().into()),
            choose: Rc::new(move |index, _| then.set_session_stays(index == 1)),
        },
    );
    let (now, then) = (backend.signer(), backend.signer());
    lapis_devtools::offer(
        cx,
        Choice {
            id: "signer",
            title: "签名服务",
            note: "从下一次连接开始",
            options: Signer::ALL.map(|(_, id, name)| (id, name)).to_vec(),
            current: Box::new(move |_| {
                let signer = now.signer();
                Signer::ALL
                    .iter()
                    .position(|it| it.0 == signer)
                    .unwrap_or(0)
            }),
            choose: Rc::new(move |index, _| then.set_signer(Signer::ALL[index].0)),
        },
    );
    const MOTIONS: [Motion; 3] = [Motion::System, Motion::Full, Motion::Reduced];
    lapis_devtools::offer(
        cx,
        Choice {
            id: "motion",
            title: "动画",
            note: "和设置里的是同一项",
            options: vec![
                ("system", "跟随系统"),
                ("full", "都有"),
                ("reduced", "减少"),
            ],
            current: Box::new(|cx| {
                if !services::are_installed(cx) {
                    return 0;
                }
                let motion = services::services(cx).settings.read(cx).appearance.motion;
                MOTIONS.iter().position(|it| *it == motion).unwrap_or(0)
            }),
            choose: Rc::new(|index, cx| {
                if services::are_installed(cx) {
                    let preferences = services::services(cx).engine.preferences();
                    preferences.update(|settings| settings.appearance.motion = MOTIONS[index]);
                }
            }),
        },
    );
}

/// What becomes of what the settings try.
#[cfg(feature = "devtools")]
fn offer_trials(backend: &Arc<fixtures::FakeBackend>, cx: &mut App) {
    use fixtures::Way;
    use lapis_devtools::Choice;

    let (now, then) = (backend.trials(), backend.trials());
    lapis_devtools::offer(
        cx,
        Choice {
            id: "proxy",
            title: "试代理时",
            note: "",
            options: Way::ALL.map(|(_, id, name)| (id, name)).to_vec(),
            current: Box::new(move |_| {
                let way = now.way();
                Way::ALL.iter().position(|it| it.0 == way).unwrap_or(0)
            }),
            choose: Rc::new(move |index, _| then.set_way(Way::ALL[index].0)),
        },
    );
    let (now, then) = (backend.trials(), backend.trials());
    lapis_devtools::offer(
        cx,
        Choice {
            id: "device",
            title: "换设备标识时",
            note: "",
            options: vec![("switches", "换得成"), ("stays", "写不下来")],
            current: Box::new(move |_| now.keeps_device().into()),
            choose: Rc::new(move |index, _| then.set_keeps_device(index == 1)),
        },
    );
}

#[cfg(not(feature = "devtools"))]
fn install_experiments(cx: &mut App) {
    use lapis_experiments::{Experiments, registry};
    cx.set_global(lapis_ui::ActiveExperiments(Experiments::new(registry::ALL)));
}

/// The page and window frame to start with. A development build comes back to
/// where its last run ended.
fn startup(source: &Source, cx: &App) -> (Route, WindowBounds) {
    let default_bounds = WindowBounds::centered(None, size(px(1180.), px(760.)), cx);
    #[cfg(feature = "devtools")]
    {
        // Made-up pages mean nothing to the service, and the other way round.
        let route = lapis_devtools::saved_route(cx)
            .filter(|_| matches!(source, Source::MadeUp { .. }))
            .and_then(|id| Route::from_id(&id))
            .unwrap_or_default();
        (
            route,
            lapis_devtools::saved_window_bounds(cx).unwrap_or(default_bounds),
        )
    }
    #[cfg(not(feature = "devtools"))]
    {
        let _ = source;
        (Route::default(), default_bounds)
    }
}
