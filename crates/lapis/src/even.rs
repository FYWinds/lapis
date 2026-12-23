//! Whether what is to stand in the middle of something does, at every scale.

use std::thread;
use std::time::Duration;

use gpui::{App, TestAppContext, VisualTestContext, Window, px, size};
use lapis_devtools::uneven;
use lapis_model::{Origin, Scene, SongId, Track};
use lapis_player::queue::{Candidate, Source};

use crate::app::keys::ToggleQueue;
use crate::login;
use crate::made_up::{self, World, until};
use crate::player::{self, Door};
use crate::services::services;
use crate::settings::{self, Section};
use crate::shell::{Shell, navigator, route::Route, side_panel};

/// How many physical pixels one of the interface can have: the scale of the
/// system and that of the settings together.
const FACTORS: [f32; 7] = [1., 1.25, 1.5, 1.75, 1.875, 2., 2.25];

/// What is off, page by page.
struct Looks<'a> {
    _world: World,
    cx: &'a mut VisualTestContext,
    off: Vec<String>,
}

impl<'a> Looks<'a> {
    fn new(cx: &'a mut TestAppContext) -> Self {
        let world = made_up::start(cx);
        cx.update(|cx| {
            settings::change(cx, |settings| {
                settings.remembered.welcomed = true;
            });
        });
        let song = Candidate {
            track: Track::Song(SongId(100_001)),
            play: None,
            podcast: None,
        };
        let source = Source {
            origin: Origin::Other,
            name: "list".into(),
            scene: Scene::Elsewhere,
        };
        let playback = cx.read(|cx| services(cx).playback.clone());
        playback.update(cx, |playback, cx| {
            playback.play_list(vec![song], Some(0), source, cx);
        });
        until(cx, "a song", |cx| playback.read(cx).song().is_some());
        let (_, cx) = cx.add_window_view(|window, cx| {
            lapis_ui::prepare_window(window, cx);
            Shell::new(Route::Home, window, cx)
        });
        // Even at every scale: what is left of the window is halved often.
        cx.simulate_resize(size(px(1440.), px(896.)));
        Self {
            _world: world,
            cx,
            off: Vec::new(),
        }
    }

    fn at(&mut self, name: &str, open: impl FnOnce(&mut Window, &mut App)) {
        self.cx.update(open);
        // Until everything has come and moves no more.
        for _ in 0..8 {
            self.cx.run_until_parked();
            thread::sleep(Duration::from_millis(5));
            self.cx.executor().advance_clock(Duration::from_millis(300));
        }
        for factor in FACTORS {
            let found = self.cx.update(|window, cx| {
                window.set_scale_factor(factor);
                window.draw(cx).clear(cx);
                uneven(window)
            });
            for (what, count) in found {
                self.off
                    .push(format!("{name} at {factor}: {count} times {what}"));
            }
        }
    }

    fn routes(&mut self, routes: &[&str]) {
        for id in routes {
            let route = Route::from_id(id).expect("there is such a page");
            self.at(id, |_, cx| navigator::go(route, cx));
        }
    }

    #[track_caller]
    fn end(self) {
        assert!(self.off.is_empty(), "{}", self.off.join("\n"));
    }
}

#[gpui::test]
fn every_component_is_even(cx: &mut TestAppContext) {
    let mut looks = Looks::new(cx);
    looks.routes(&["gallery"]);
    looks.at("queue", |window, cx| {
        window.dispatch_action(Box::new(ToggleQueue), cx);
    });
    looks.at("comments", |_, cx| side_panel::show_comments(cx));
    looks.at("player", |_, cx| player::open(Door::Bar, cx));
    looks.at("login", |_, cx| login::open(cx));
    looks.end();
}

#[gpui::test]
fn the_pages_for_songs_are_even(cx: &mut TestAppContext) {
    let mut looks = Looks::new(cx);
    looks.routes(&["home", "liked", "recent", "daily", "roam", "charts"]);
    looks.routes(&["playlist/2", "album/1", "artist/1", "search/a"]);
    looks.end();
}

#[gpui::test]
fn the_other_pages_are_even(cx: &mut TestAppContext) {
    let mut looks = Looks::new(cx);
    looks.routes(&["podcasts", "podcast/1", "episode/1"]);
    looks.routes(&["collection", "local", "downloads", "cloud"]);
    looks.end();
}

#[gpui::test]
fn the_settings_are_even(cx: &mut TestAppContext) {
    let mut looks = Looks::new(cx);
    for section in Section::ALL {
        looks.at(section.name(), |_, cx| settings::open_at(*section, "", cx));
    }
    looks.end();
}
