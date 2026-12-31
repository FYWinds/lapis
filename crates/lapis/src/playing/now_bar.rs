use gpui::{
    App, Bounds, Context, Entity, IntoElement, Pixels, Render, Subscription, Window, prelude::*, px,
};
use lapis_model::PlayState;
use lapis_ui::{
    BarState, FloatRegion, IconName, Link, NowPlaying, PlayerBar, TipAnchor, Toast, toast,
};
use std::rc::Rc;

use crate::data::artwork;
use crate::player::{self, Door};
use crate::playing::controls::{self, Controls, Fit};
use crate::playing::now::{self, Now};
use crate::playing::{track_menu, transport};
use crate::services::services;
use crate::shell::navigator;
use crate::shell::route::Route;
use crate::shell::side_panel::SidePanel;

/// The player bar: the current track and its controls.
pub struct NowBar {
    panel: Entity<SidePanel>,
    /// The whole bar. Menus opened from its buttons appear above it.
    region: FloatRegion,
    /// Where the cover is, and whether it is hidden while it moves to or from
    /// the full page.
    cover: FloatRegion,
    is_away: bool,
    /// Where the like button is. The like shortcut shows its message there.
    heart: TipAnchor,
    controls: Entity<Controls>,
    _watching: [Subscription; 5],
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
            _ => Link::new(now.title.clone(), |_, cx| player::open(Door::Bar, cx)),
        };
        NowPlaying {
            cover,
            title,
            artists: now.by.clone(),
            progress: now.progress(cx),
            state,
            remark: now::remark(cx),
            marks,
            open: Rc::new(|_, cx| player::open(Door::Bar, cx)),
            menu: Rc::new(track_menu::current),
            place: self.cover.clone(),
            is_away: self.is_away,
        }
    }

    /// The state of the buttons, which the full page shares.
    pub fn controls(&self) -> &Entity<Controls> {
        &self.controls
    }

    /// Where the bar was last drawn.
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

    /// Handles the like shortcut: toggles the like and shows a message above
    /// the button.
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
            // The bar has no like button for podcasts to show the message at.
            toast(cx, Toast::new(said).icon(IconName::ThumbsUp));
        }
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
            .volume(controls.volume(&fit))
            .on_play_pause(|_, cx| services(cx).playback.read(cx).toggle(cx))
            .on_seek(|to, _, cx| transport::seek(to, cx));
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
