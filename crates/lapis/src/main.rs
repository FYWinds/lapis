#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod fixtures;
mod pages;
mod player;
mod route;
mod shell;
mod sidebar;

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
            let window = cx.open_window(options, move |window, cx| {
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
