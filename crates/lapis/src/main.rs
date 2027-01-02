#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod comments;
mod data;
mod desktop;
#[cfg(feature = "devtools")]
mod dev;
mod dialogs;
mod elsewhere;
mod engine;
mod links;
mod login;
mod lyrics;
#[cfg(all(test, feature = "devtools"))]
mod made_up;
mod messages;
mod onboarding;
mod pages;
mod player;
mod playing;
#[cfg(not(feature = "devtools"))]
mod seams;
mod search;
mod services;
mod settings;
mod shell;
mod song_list;
mod text;
mod things;
mod wiki;
mod words;

use std::{cell::Cell, rc::Rc, sync::Arc, time::Duration};

use async_channel::Receiver;
use gpui::{App, AppContext as _, TitlebarOptions, WindowHandle, WindowOptions};
use gpui_base::Root;

use app::main_window::MainWindow;
use app::{debug_panel, graphics, keys, logs, looks, memory, place, scale, updates};
#[cfg(feature = "devtools")]
use dev::seams;
use engine::{Engine, Ground, Source, Taken, instance, setup};

/// By then everything needed to show the first page has been created.
const STARTED: Duration = Duration::from_secs(10);
/// Time limit for saving when the Windows session ends. Windows considers a program
/// hung after five seconds.
const PATIENCE: Duration = Duration::from_secs(2);

fn main() {
    setup::answer_updater(desktop::forget);
    let home = setup::Home::here();
    let source = seams::source();
    let ground = match Ground::take(&source) {
        Ok(Taken::Ours(ground)) => Arc::new(ground),
        Ok(Taken::Running(dir)) => {
            if !instance::call(&dir, passed_on().as_deref()) {
                instance::complain(text::app::not_answering());
            }
            return;
        }
        Err(error) => {
            let is_portable = home.is_some_and(|home| home.data().is_some());
            let said = if is_portable {
                text::app::no_portable_data()
            } else {
                text::app::no_data_folder()
            };
            instance::complain(&format!("{said}\n\n{error}"));
            return;
        }
    };
    logs::start(ground.dir());
    if let Some(home) = home {
        home.step_out();
        if home.finish_update() {
            return logs::finish();
        }
    }
    let (ring, rings) = async_channel::unbounded();
    let answering = instance::answer(ground.dir(), move |message| {
        // Only fails while the program is shutting down.
        let _ = ring.try_send(message);
    });
    if let Err(error) = answering {
        log::error!("a second instance cannot bring up this window: {error}");
    }

    let engine = Rc::new(Cell::new(None));
    let left = engine.clone();
    let is_leaving = Rc::new(Cell::new(false));
    let leaves = is_leaving.clone();
    gpui_platform::application()
        .with_assets(lapis_ui::Assets)
        .run(move |cx: &mut App| {
            // Closing the engine can exceed the time limit for quit handlers, so
            // it is done below, after the window has closed. When the Windows
            // session ends, gpui exits the process without returning from `run`,
            // so everything has to be saved here.
            cx.on_app_quit(move |cx| {
                let engine = services::engine(cx);
                let is_last_chance = desktop::is_session_ending(cx);
                left.set(engine.clone());
                leaves.set(updates::is_leaving(cx));
                // This runs after all quit handlers were called, some of which
                // change settings. It blocks, so gpui's time limit does not
                // interrupt it.
                async move {
                    if let Some(engine) = engine.filter(|_| is_last_chance) {
                        log::info!("the Windows session ends");
                        Engine::save_within(engine, PATIENCE);
                    }
                }
            })
            .detach();
            start(ground, source, rings, cx);
        });
    if let Some(engine) = engine.take() {
        Engine::close(engine);
    }
    if is_leaving.get()
        && let Some(home) = home
        && let Err(error) = home.hand_over([""; 0])
    {
        log::error!("cannot start the update: {error}");
        instance::complain(text::app::no_updater());
    }
    logs::finish();
}

/// The address that the program was started with, if it was started by a link on
/// the website.
fn passed_on() -> Option<String> {
    let mut args = std::env::args().skip(1);
    args.find(|it| links::passed_on(it).is_some())
}

fn start(ground: Arc<Ground>, source: Source, rings: Receiver<Option<String>>, cx: &mut App) {
    let settings = ground.preferences().get();
    let is_hidden = desktop::starts_hidden(&settings);
    looks::init(&settings.appearance, cx);
    seams::init(&source, cx);
    keys::bind(settings.clone(), cx);

    desktop::identify(cx);
    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();

    if let Some(link) = passed_on().as_deref().and_then(links::passed_on) {
        links::open(link, cx);
    }
    let route = seams::saved_route(&source, cx).unwrap_or_default();
    let saved = settings.remembered.main_window.as_ref();
    let screen = place::screen(saved, cx);
    let room = screen.as_ref().map(|it| it.visible_bounds().size);
    let scale = scale::begin(settings.appearance.scale, room, cx);
    let options = WindowOptions {
        window_bounds: Some(place::first(saved, screen.as_ref(), scale, cx)),
        display_id: screen.map(|it| it.id()),
        window_min_size: Some(scale.outside(scale::LEAST)),
        show: !is_hidden,
        // The shell draws the title bar.
        titlebar: Some(TitlebarOptions {
            title: Some("lapis".into()),
            appears_transparent: true,
            ..Default::default()
        }),
        ..Default::default()
    };
    let options = seams::window_options(options, cx);
    let window = cx.open_window(options, move |window, cx| {
        window.set_content_scale(scale.factor(), cx);
        lapis_ui::prepare_window(window, cx);
        debug_panel::attach(window, cx);
        seams::attach_main_window(window, cx);
        desktop::attach(window, cx);
        window
            .observe_window_appearance(|_, cx| lapis_ui::system_appearance_changed(cx))
            .detach();
        let main = cx.new(|cx| MainWindow::new(ground, source, route, window, cx));
        cx.new(|cx| Root::new(main, window, cx))
    });
    // Dropping the task would cancel opening the window.
    cx.spawn(async move |cx| {
        let window: WindowHandle<Root> = window.await.expect("cannot open the main window");
        cx.spawn(async move |cx| graphics::complain_if_missing(window.into(), cx).await)
            .detach();
        cx.spawn(async move |cx| {
            cx.background_executor().timer(STARTED).await;
            cx.background_spawn(async { memory::give_back() }).await;
        })
        .detach();
        while let Ok(message) = rings.recv().await {
            // Another instance was started. The window may be hidden.
            cx.update(|cx| {
                desktop::show_main(cx);
                if let Some(link) = message.as_deref().and_then(links::passed_on) {
                    links::open(link, cx);
                }
            });
        }
    })
    .detach();
}
