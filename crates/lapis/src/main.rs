#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod artwork;
mod fixtures;
mod library;
mod navigator;
mod now_bar;
mod pages;
mod player;
mod route;
mod services;
mod shell;
mod sidebar;
mod song_list;
mod songs;
mod top_bar;

use std::sync::Arc;

use gpui::{App, AppContext as _, TitlebarOptions, WindowBounds, WindowOptions, px, size};
use gpui_base::Root;

use route::Route;
use shell::Shell;

fn main() {
    gpui_platform::application()
        .with_assets(lapis_ui::Assets)
        .run(|cx: &mut App| {
            lapis_ui::init(
                cx,
                lapis_ui::AppearanceMode::default(),
                lapis_ui::ColorScheme::default(),
            );
            install_experiments(cx);
            shell::bind_keys(cx);

            let backend = Arc::new(fixtures::FakeBackend::new(cx.background_executor().clone()));
            services::install(backend.clone(), fixtures::load_picture, cx);
            #[cfg(feature = "devtools")]
            offer_choices(backend, cx);

            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            let (route, bounds) = startup(cx);
            let options = WindowOptions {
                window_bounds: Some(bounds),
                window_min_size: Some(size(px(960.), px(600.))),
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
                window
                    .observe_window_appearance(|_, cx| lapis_ui::system_appearance_changed(cx))
                    .detach();
                let shell = cx.new(|cx| Shell::new(route, window, cx));
                cx.new(|cx| Root::new(shell, window, cx))
            });
            // Dropping the task would cancel opening the window.
            cx.foreground_executor()
                .spawn(async move {
                    window.await.expect("the main window opens");
                })
                .detach();
        });
}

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
fn offer_choices(backend: Arc<fixtures::FakeBackend>, cx: &mut App) {
    use fixtures::Scene;
    use lapis_devtools::Choice;
    use lapis_ui::MorphStyle;
    use now_bar::ModeMotion;

    let now = backend.clone();
    lapis_devtools::offer(
        cx,
        Choice {
            id: "scene",
            title: "假数据",
            note: "编造的服务怎么回答。切换后重新打开当前页面",
            options: Scene::ALL.map(|(_, id, name)| (id, name)).to_vec(),
            current: Box::new(move |_| {
                let scene = now.scene();
                Scene::ALL.iter().position(|it| it.0 == scene).unwrap_or(0)
            }),
            choose: std::rc::Rc::new(move |index, cx| {
                backend.set_scene(Scene::ALL[index].0);
                services::reload(cx);
                navigator::restart(cx);
            }),
        },
    );
    lapis_devtools::offer(
        cx,
        Choice {
            id: "mode-motion",
            title: "播放模式的切换动画",
            note: "点播放条左边的模式按钮看",
            options: MorphStyle::ALL
                .map(|style| (style.id(), style.name()))
                .to_vec(),
            current: Box::new(|cx| {
                let style = cx.try_global::<ModeMotion>().map(|it| it.0);
                let is = |it: &MorphStyle| Some(*it) == style;
                MorphStyle::ALL.iter().position(is).unwrap_or(0)
            }),
            choose: std::rc::Rc::new(|index, cx| cx.set_global(ModeMotion(MorphStyle::ALL[index]))),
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
fn startup(cx: &App) -> (Route, WindowBounds) {
    let default_bounds = WindowBounds::centered(None, size(px(1180.), px(760.)), cx);
    #[cfg(feature = "devtools")]
    {
        let route = lapis_devtools::saved_route(cx)
            .and_then(|id| Route::from_id(&id))
            .unwrap_or_default();
        (
            route,
            lapis_devtools::saved_window_bounds(cx).unwrap_or(default_bounds),
        )
    }
    #[cfg(not(feature = "devtools"))]
    {
        (Route::default(), default_bounds)
    }
}
