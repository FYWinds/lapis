use gpui::{
    App, Bounds, Context, Entity, IntoElement, Pixels, Render, Subscription, Window, prelude::*, px,
};
use lapis_model::PlayState;
use lapis_player::Player;
use lapis_player::queue::Queue;
use lapis_ui::{
    BarState, FloatRegion, IconName, Link, NowPlaying, PlayerBar, TipAnchor, Toast, toast,
};
use std::rc::Rc;
use std::time::Duration;

use crate::controls::{self, Controls, Fit, SPEEDS, set_speed};
use crate::now::{self, Now};
use crate::player::{self, From};
use crate::route::Route;
use crate::services::services;
use crate::side_panel::SidePanel;
use crate::{artwork, navigator, track_menu};

/// How far the buttons beside the large one jump in a podcast.
pub const LEAP: Duration = Duration::from_secs(15);

/// The player bar: what plays, and the controls for it.
pub struct NowBar {
    panel: Entity<SidePanel>,
    /// The whole bar: what opens from it opens above it.
    region: FloatRegion,
    /// Where the cover is, and whether it is on its way to the full page.
    cover: FloatRegion,
    is_away: bool,
    /// Where the heart is, which a key gives as well.
    heart: TipAnchor,
    controls: Entity<Controls>,
    _watching: [Subscription; 5],
}

pub fn player(cx: &App) -> &Player {
    services(cx).engine.player()
}

pub fn queue(cx: &App) -> &Queue {
    &services(cx).playback.read(cx).snapshot().queue
}

/// Jumps to a place in the track, from 0 to 1.
pub fn seek(to: f32, cx: &App) {
    let player = player(cx);
    if let Some(length) = player.position().length {
        player.seek(length.mul_f32(to.clamp(0., 1.)));
    }
}

/// Jumps on by some time, or back.
pub fn leap(by: Duration, back: bool, cx: &App) {
    let player = player(cx);
    let at = player.position();
    let to = if back {
        at.at.saturating_sub(by)
    } else {
        at.length
            .map_or(at.at + by, |length| (at.at + by).min(length))
    };
    player.seek(to);
}

impl NowBar {
    pub fn new(panel: Entity<SidePanel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (playback, library, settings) = {
            let services = services(cx);
            (
                services.playback.clone(),
                services.library.clone(),
                services.settings.clone(),
            )
        };
        let controls = cx.new(|cx| Controls::new(window, cx));
        Self {
            _watching: [
                cx.observe(&playback, |_, _, cx| cx.notify()),
                cx.observe(&library, |_, _, cx| cx.notify()),
                cx.observe(&panel, |_, _, cx| cx.notify()),
                cx.observe(&settings, |_, _, cx| cx.notify()),
                cx.observe(&controls, |_, _, cx| cx.notify()),
            ],
            panel,
            controls,
            region: FloatRegion::new(),
            cover: FloatRegion::new(),
            is_away: false,
            heart: TipAnchor::new(),
        }
    }

    fn now(&self, now: Now, window: &mut Window, cx: &mut App) -> NowPlaying {
        let state = match &services(cx).playback.read(cx).snapshot().state {
            PlayState::Loading => BarState::Loading,
            PlayState::Failed(_) => now::trouble(cx).map_or(BarState::Sounding, BarState::Failed),
            _ => BarState::Sounding,
        };
        let cover = artwork::cover(&now.artwork, now.seed, px(48.), window, cx);
        let mut marks = Vec::new();
        if !now.is_episode() {
            marks.push(now.quality_mark(Some(&self.region), cx).into_any_element());
        }
        let heart = now.like_button("like", cx);
        marks.extend(heart.map(|heart| heart.anchor(&self.heart).into_any_element()));
        let title = match now.track {
            lapis_model::Track::Episode(id) => Link::new(now.title.clone(), move |_, cx| {
                navigator::go(Route::Episode(id), cx);
            }),
            _ => Link::new(now.title.clone(), |_, cx| player::open(From::Bar, cx)),
        };
        NowPlaying {
            cover,
            title,
            artists: now.by.clone(),
            progress: now.progress(cx),
            state,
            marks,
            open: Rc::new(|_, cx| player::open(From::Bar, cx)),
            menu: Rc::new(track_menu::current),
            place: self.cover.clone(),
            is_away: self.is_away,
        }
    }

    /// What the full page has the same buttons from.
    pub fn controls(&self) -> &Entity<Controls> {
        &self.controls
    }

    /// Where the bar and the cover on it were drawn last.
    pub fn place(&self) -> Bounds<Pixels> {
        self.region.bounds()
    }

    pub fn cover_place(&self) -> Bounds<Pixels> {
        self.cover.bounds()
    }

    pub fn set_away(&mut self, is_away: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.is_away, is_away) != is_away {
            cx.notify();
        }
    }

    /// What the key for it does: gives the heart or takes it back, and says so
    /// there.
    pub fn like(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(now) = Now::get(cx) else {
            return;
        };
        let Some(said) = now::like(&now, cx) else {
            return;
        };
        if now.song.is_some() {
            self.heart.flash(said, window, cx);
        } else {
            // There is no heart for a podcast to say it over.
            toast(cx, Toast::new(said).icon(IconName::ThumbsUp));
        }
    }
}

/// Podcasts go on at the next speed there is.
pub fn next_speed(cx: &App) {
    let speed = services(cx).settings.read(cx).remembered.podcast_speed;
    let faster = SPEEDS.iter().find(|it| **it > speed + 0.001);
    set_speed(*faster.unwrap_or(&SPEEDS[0]), cx);
}

/// Shows the lyrics on the desktop or hides them, and says which.
pub fn toggle_desktop_lyrics(cx: &App) -> &'static str {
    let preferences = services(cx).engine.preferences();
    let shown = !preferences.get().desktop_lyrics.shown;
    preferences.update(|settings| settings.desktop_lyrics.shown = shown);
    if shown {
        "桌面歌词已打开"
    } else {
        "桌面歌词已关闭"
    }
}

impl Render for NowBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let there = Now::get(cx);
        let is_episode = there.as_ref().is_some_and(Now::is_episode);
        let now = there.map(|there| self.now(there, window, cx));
        let playing = services(cx).playback.read(cx).is_playing();
        let (open, on_queue) = {
            let panel = self.panel.read(cx);
            (panel.is_open(), panel.shows_queue(cx))
        };
        let fit = Fit::bar("bar", &self.region);
        let controls = self.controls.read(cx);
        let bar = PlayerBar::new("player-bar", &self.region)
            .now(now)
            .playing(playing)
            .panel_open(open)
            .mode(controls.mode(&fit, cx))
            .back(controls.back(&fit, cx))
            .forward(controls::forward(&fit, cx))
            .volume(controls.volume(&fit, cx))
            .on_play_pause(|_, cx| services(cx).playback.read(cx).toggle(cx))
            .on_seek(|to, _, cx| seek(to, cx));
        let chapters = services(cx).playback.read(cx).chapters().cloned();
        let bar = match chapters {
            Some(chapters) => bar.naming(move |at| chapters.name_at(at)),
            None => bar,
        };
        let panel = self.panel.clone();
        bar.tool(if is_episode {
            controls::sleep_button(&fit, cx).into_any_element()
        } else {
            controls::lyrics_button(&fit, cx).into_any_element()
        })
        .tool(controls::sound_button(&fit))
        .tool(controls::queue_button(&fit, on_queue, move |_, cx| {
            panel.update(cx, |panel, cx| panel.toggle_queue(cx));
        }))
    }
}

/// The volume a step up or down, by a key.
pub fn turn_volume(by: i16, cx: &App) {
    let preferences = services(cx).engine.preferences();
    preferences.update(|settings| {
        let volume = i16::from(settings.remembered.volume) + by;
        settings.remembered.volume = volume.clamp(0, 100) as u8;
        settings.remembered.muted = false;
    });
}
