#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod comments;
mod data;
mod desktop;
#[cfg(feature = "devtools")]
mod dev;
mod dialogs;
mod engine;
mod login;
mod lyrics;
#[cfg(all(test, feature = "devtools"))]
mod made_up;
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
mod words;

use std::{cell::Cell, rc::Rc, sync::Arc};

use async_channel::Receiver;
use gpui::{
    App, AppContext as _, TitlebarOptions, WindowBounds, WindowHandle, WindowOptions, px, size,
};
use gpui_base::Root;

use app::main_window::MainWindow;
use app::{keys, logs, looks, scale};
#[cfg(feature = "devtools")]
use dev::seams;
use engine::{Engine, Ground, Source, Taken, instance};

fn main() {
    let source = seams::source();
    let ground = match Ground::take(&source) {
        Ok(Taken::Ours(ground)) => Arc::new(ground),
        Ok(Taken::Running(dir)) => {
            if !instance::call(&dir) {
                instance::complain(text::app::not_answering());
            }
            return;
        }
        Err(error) => {
            instance::complain(&format!("{}\n\n{error}", text::app::no_data_folder()));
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
    let is_hidden = desktop::starts_hidden(&settings);
    let chosen_scale = settings.appearance.scale;
    looks::init(&settings.appearance, cx);
    seams::init(&source, cx);
    keys::bind(settings, cx);

    desktop::identify(cx);
    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();

    let route = seams::saved_route(&source, cx).unwrap_or_default();
    let bounds = seams::saved_bounds(cx);
    let scale = scale::begin(chosen_scale, bounds.as_ref(), cx);
    let bounds = bounds.unwrap_or_else(|| {
        let size = scale.outside(size(px(1180.), px(760.)));
        WindowBounds::centered(None, size, cx)
    });
    let options = WindowOptions {
        window_bounds: Some(bounds),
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
        let _window: WindowHandle<Root> = window.await.expect("the main window opens");
        while rings.recv().await.is_ok() {
            // It may be hidden.
            cx.update(|cx| desktop::show_main(cx));
        }
    })
    .detach();
}
