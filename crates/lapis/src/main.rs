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
#[cfg(feature = "devtools")]
mod dev;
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
#[cfg(not(feature = "devtools"))]
mod seams;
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
mod stock;
mod switch;
mod tag_picker;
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

#[cfg(feature = "devtools")]
use dev::seams;
use engine::{Engine, Ground, Source, Taken, instance};
use main_window::MainWindow;

fn main() {
    let source = seams::source();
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
    let bounds = seams::saved_bounds(cx)
        .unwrap_or_else(|| WindowBounds::centered(None, size(px(1180.), px(760.)), cx));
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
    let options = seams::window_options(options, cx);
    let window = cx.open_window(options, move |window, cx| {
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
