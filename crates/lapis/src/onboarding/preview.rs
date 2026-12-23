//! What the chosen home page and the chosen page of the current song look like:
//! the window of the application itself, small and with an example in it.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use gpui::{
    AnyElement, App, AppContext as _, AsyncWindowContext, BoxShadow, Context, Entity, IntoElement,
    Render, Task, Window, black, div, point, prelude::*, px, size,
};
use lapis_store::Settings;
use lapis_store::settings::Home;
use lapis_ui::{ActiveTheme, Miniature};

use super::example;
use crate::data::artwork::ArtworkCache;
use crate::elsewhere::Elsewhere;
use crate::pages::{self, HomeData};
use crate::player::Door;
use crate::services::{Services, services};
use crate::settings::now;
use crate::shell::navigator::Navigator;
use crate::shell::parts::{self, Parts};

/// The window that is shown. It grows with the one around it where it would
/// not be drawn much smaller than it is.
const WIDTH: f32 = 1180.;
const HEIGHT: f32 = 760.;
const LARGEST: f32 = 0.8;
const RADIUS: f32 = 14.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Home,
    Player,
}

pub struct Preview {
    elsewhere: Elsewhere,
    pages: Entity<Pages>,
    artwork: Entity<ArtworkCache>,
    view: View,
}

impl Preview {
    /// `pictures` are those of the example. `None` when the window is gone.
    pub fn new(pictures: Vec<Bytes>, cx: &mut AsyncWindowContext) -> Option<Self> {
        let services = cx.update(|_, cx| {
            let content = example::content(now(cx), pictures);
            Services::example(content, cx)
        });
        Self::of(services.ok()?, cx)
    }

    fn of(services: Services, cx: &mut AsyncWindowContext) -> Option<Self> {
        let window = cx.window_handle();
        let artwork = services.artwork.clone();
        let elsewhere = Elsewhere::new(services);
        let there = elsewhere.clone();
        let pages = elsewhere.run(cx, |cx| {
            cx.update_window(window, |_, window, cx| {
                cx.new(|cx| Pages::new(there, window, cx))
            })
        });
        Some(Self {
            pages: pages.ok()?,
            elsewhere,
            artwork,
            view: View::Home,
        })
    }

    /// Goes there, as one does in the application.
    pub fn show(&mut self, view: View, cx: &App) {
        self.view = view;
        self.follow(cx);
    }

    /// Has it be as the settings say now.
    pub fn follow(&self, cx: &App) {
        self.go(now(cx), cx);
    }

    fn go(&self, settings: Arc<Settings>, cx: &App) {
        let (elsewhere, pages) = (self.elsewhere.clone(), self.pages.clone());
        let view = self.view;
        cx.spawn(async move |cx| {
            elsewhere.run(cx, |cx| {
                // One after the other: a page that is not open yet need not turn
                // into another one on its way.
                pages.update(cx, |pages, cx| pages.take(settings, cx));
                pages.update(cx, |pages, cx| pages.show(view, cx));
            });
        })
        .detach();
    }

    pub fn draw(&self, width: f32) -> AnyElement {
        let grown = (width / LARGEST / WIDTH).max(1.);
        let window = size(px(WIDTH * grown), px(HEIGHT * grown));
        Miniature::new(self.elsewhere.draw(self.pages.clone()), window, px(width))
            .radius(px(RADIUS))
            .into_any_element()
    }

    /// The pictures take room on the graphics card until they are given up.
    pub fn let_go(&self, cx: &mut App) {
        self.artwork.update(cx, ArtworkCache::drop_all);
        let player = self.pages.read(cx).parts.player.clone();
        player.update(cx, |player, cx| player.let_go(cx));
    }
}

/// The frame it stands in, which is there before it.
pub fn frame(width: f32, preview: Option<&Preview>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    div()
        .relative()
        .flex_none()
        .w(px(width))
        .h(px(width * HEIGHT / WIDTH))
        .rounded(px(RADIUS))
        .bg(theme.window)
        .shadow(vec![BoxShadow {
            color: black().opacity(0.65),
            offset: point(px(0.), px(40.)),
            blur_radius: px(45.),
            spread_radius: px(-20.),
            inset: false,
        }])
        .children(preview.map(|preview| preview.draw(width)))
        .child(
            div()
                .absolute()
                .inset(px(-1.))
                .rounded(px(RADIUS + 1.))
                .border_1()
                .border_color(theme.border_strong),
        )
        .into_any_element()
}

/// All of the window. It is made, told of something and drawn with the services
/// of the example.
struct Pages {
    parts: Parts,
    settings: Entity<Arc<Settings>>,
    home: Home,
    data: Entity<HomeData>,
    _ticking: Task<()>,
}

impl Pages {
    fn new(elsewhere: Elsewhere, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (settings, playback) = {
            let services = services(cx);
            (services.settings.clone(), services.playback.clone())
        };
        let home = settings.read(cx).appearance.home;
        let data = example::home(cx);
        let page = pages::home(home, data.clone(), cx);
        let navigator = cx.new(|_| Navigator::new(page, window));
        Self {
            parts: Parts::new(navigator, window, cx),
            settings,
            home,
            data,
            // What plays says so every second.
            _ticking: cx.spawn(async move |_, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    elsewhere.run(cx, |cx| playback.update(cx, |_, cx| cx.notify()));
                }
            }),
        }
    }

    fn take(&mut self, settings: Arc<Settings>, cx: &mut Context<Self>) {
        let home = settings.appearance.home;
        self.settings.update(cx, |now, cx| {
            if *now != settings {
                *now = settings;
                cx.notify();
            }
        });
        // The application has no way from one to another that could be seen.
        if std::mem::replace(&mut self.home, home) != home {
            let page = pages::home(home, self.data.clone(), cx);
            let navigator = self.parts.navigator.clone();
            navigator.update(cx, |navigator, cx| navigator.show(page, cx));
        }
    }

    fn show(&mut self, view: View, cx: &mut Context<Self>) {
        self.parts.player.update(cx, |player, cx| match view {
            View::Home => player.close(cx),
            View::Player => player.open(Door::Bar, cx),
        });
    }
}

impl Render for Pages {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        parts::ground(cx)
            .child(self.parts.draw(window, cx))
            .child(parts::window_controls())
    }
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use std::io::Cursor;
    use std::thread;
    use std::time::Instant;

    use gpui::{Modifiers, TestAppContext};
    use image::{ImageFormat, RgbImage};
    use lapis_fixtures::Scene;
    use lapis_store::settings::PageStyle;

    use super::*;
    use crate::made_up;

    /// A window with nothing else in it.
    #[derive(Default)]
    struct Alone(Option<Preview>);

    impl Render for Alone {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(frame(600., self.0.as_ref(), cx))
        }
    }

    /// Whatever would ask the services of the application for something, or
    /// change something there, finds none here and ends the test.
    #[gpui::test]
    fn it_has_nothing_to_do_with_the_application(cx: &mut TestAppContext) {
        let (_world, engine, _) = made_up::engine(Scene::Usual, cx);
        let mut picture = Cursor::new(Vec::new());
        RgbImage::new(4, 4)
            .write_to(&mut picture, ImageFormat::Png)
            .expect("it is written to memory");
        let pictures = vec![picture.into_inner().into(); example::PICTURES];
        let settings = Settings::default();
        let content = example::content(Arc::new(settings.clone()), pictures);
        let (alone, cx) = cx.add_window_view(|_, _| Alone::default());
        let services = cx.update(|_, cx| Services::example_on(Arc::new(engine), content, cx));
        let mut there = cx.update(|window, cx| window.to_async(cx));
        let preview = Preview::of(services, &mut there).expect("there is a window");
        let pages = preview.pages.clone();
        alone.update(cx, |alone, cx| {
            alone.0 = Some(preview);
            cx.notify();
        });

        let homes = Home::ALL.iter().map(|home| (*home, View::Home));
        let mut settings = settings;
        let mut go = |change: &dyn Fn(&mut Settings), view, cx: &mut gpui::VisualTestContext| {
            change(&mut settings);
            let settings = Arc::new(settings.clone());
            alone.update(cx, |alone, cx| {
                let preview = alone.0.as_mut().expect("it was put there");
                preview.view = view;
                preview.go(settings, cx);
            });
            // The way there, and a second of the song.
            let begun = Instant::now();
            while begun.elapsed() < Duration::from_millis(700) {
                cx.run_until_parked();
                cx.update(|window, _| window.refresh());
                thread::sleep(Duration::from_millis(16));
            }
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
            cx.simulate_click(point(px(60.), px(40.)), Modifiers::default());
            cx.simulate_keystrokes("tab right escape");
            let is_open = cx.read(|cx| pages.read(cx).parts.player.read(cx).is_open());
            assert_eq!(is_open, view == View::Player);
            assert!(cx.update(|window, cx| window.focused(cx).is_none()));
        };
        for (home, view) in homes {
            go(&|settings| settings.appearance.home = home, view, cx);
        }
        for style in PageStyle::ALL {
            go(
                &|settings| settings.now_playing.style = *style,
                View::Player,
                cx,
            );
        }
        go(
            &|settings| settings.appearance.home = Home::Cover,
            View::Home,
            cx,
        );
        let route = cx.read(|cx| pages.read(cx).parts.navigator.read(cx).current().route);
        assert_eq!(route, crate::shell::route::Route::Home);
    }
}
