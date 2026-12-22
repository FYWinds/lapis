use std::time::{Duration, Instant};

use gpui::{
    AnyElement, AnyView, App, Context, Div, Effect, Entity, FocusHandle, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, NavigationDirection, Render, StyleRefinement, Subscription,
    Window, div, prelude::*, px, with_effect,
};
use gpui_base::{Easing, TextSelectionLayer, spring};
use lapis_ui::metrics::{BAR_ROOM, FLOAT_GAP, PLAYER_BAR, SIDEBAR, TOP_BAR};
use lapis_ui::{
    ActiveTheme, ComponentMeta, ComponentUse, FloatLayer, PageRoom, PageTint, Palette, ToastLayer,
    Wash, WindowControls, component_meta, inert, motion,
};

use crate::desktop;
use crate::dialogs;
use crate::keys::{
    self, DesktopLyrics, FocusSearch, GoBack, GoForward, LeapBack, LeapOn, Like, Next, OpenPlayer,
    OpenSettings, PlayPause, Previous, ToggleQueue, VolumeDown, VolumeUp,
};
use crate::login::LoginLayer;
use crate::navigator::{self, Navigator};
use crate::now::Now;
use crate::now_bar::{self, NowBar};
use crate::onboarding::Onboarding;
use crate::playback::Turned;
use crate::player::{self, PlayerPage, Sheet};
use crate::route::Route;
use crate::services::services;
use crate::settings::{self, SettingsLayer};
use crate::side_panel::{self, SidePanel};
use crate::sidebar::Sidebar;
use crate::top_bar::TopBar;

static META: ComponentMeta = component_meta!("Shell");

/// How long the page before takes to be gone.
const PAGE_OUT: Duration = Duration::from_millis(80);
/// And how long the next one takes to be there.
const PAGE_IN: Duration = Duration::from_millis(300);

/// The frame of the main window. The page fills all of it; the sidebar, the
/// capsules of the top bar and the player bar are glass floating over it.
pub struct Shell {
    navigator: Entity<Navigator>,
    /// Takes the keyboard focus when the user presses on nothing in particular.
    focus: FocusHandle,
    sidebar: Entity<Sidebar>,
    top_bar: Entity<TopBar>,
    now_bar: Entity<NowBar>,
    panel: Entity<SidePanel>,
    player: Entity<PlayerPage>,
    settings: Entity<SettingsLayer>,
    login: Entity<LoginLayer>,
    onboarding: Entity<Onboarding>,
    /// The page on screen, by the count of page changes, and what was there
    /// before it until that has faded.
    page: (usize, AnyView),
    leaving: Option<(AnyView, Instant)>,
    /// When the page began to come.
    arrived: Option<Instant>,
    /// The room the panel left for the page in the last frame.
    room: PageRoom,
    /// The colours of what plays, or of what played before until those arrive.
    palette: Palette,
    _watching: [Subscription; 7],
}

impl Shell {
    pub fn new(route: Route, window: &mut Window, cx: &mut Context<Self>) -> Self {
        lapis_ui::set_title_bar(window, px(TOP_BAR), cx);
        let navigator = navigator::install(route, window, cx);
        let focus = cx.focus_handle();
        // The keys have to land somewhere from the start.
        window.focus(&focus, cx);
        let playback = services(cx).playback.clone();
        let artwork = services(cx).artwork.clone();
        let engine = &services(cx).engine;
        engine.set_display_scale(window.scale_factor());
        desktop::tell_player(cx);
        let panel = cx.new(SidePanel::new);
        let now_bar = cx.new(|cx| NowBar::new(panel.clone(), window, cx));
        let controls = now_bar.read(cx).controls().clone();
        let player =
            cx.new(|cx| PlayerPage::new(now_bar.clone(), panel.clone(), controls, window, cx));
        let page = navigator.read(cx);
        Self {
            page: (page.turns(), page.current().view.clone()),
            leaving: None,
            arrived: None,
            room: PageRoom::get(cx),
            sidebar: cx.new(|cx| Sidebar::new(navigator.clone(), cx)),
            top_bar: cx.new(|cx| TopBar::new(navigator.clone(), window, cx)),
            now_bar,
            player,
            _watching: [
                // Without a focus no key would arrive anywhere.
                cx.on_focus_lost(window, |this, window, cx| {
                    let around = window.focus_lost_restore_target(cx);
                    around.unwrap_or(this.focus.clone()).focus(window, cx);
                }),
                cx.observe(&navigator, |_, _, cx| cx.notify()),
                cx.observe(&panel, |_, _, cx| cx.notify()),
                cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify()),
                // The colours of the playing cover arrive with the cover.
                cx.observe(&artwork, |_, _, cx| cx.notify()),
                cx.observe_window_activation(window, |_, _, cx| desktop::tell_player(cx)),
                cx.observe_window_bounds(window, |_, window, cx| {
                    let scale = window.scale_factor();
                    services(cx).engine.set_display_scale(scale);
                }),
            ],
            panel,
            settings: cx.new(|cx| SettingsLayer::new(window, cx)),
            login: cx.new(LoginLayer::new),
            onboarding: cx.new(|cx| Onboarding::new(window, cx)),
            navigator,
            focus,
            palette: Palette::NEUTRAL,
        }
    }

    /// The colours of what plays; `None` until the cover is there.
    fn palette(cx: &App) -> Option<Palette> {
        if services(cx).playback.read(cx).track().is_none() {
            return Some(Palette::NEUTRAL);
        }
        let now = Now::get(cx)?;
        // Nothing of the song before, and nothing made up either.
        if now.artwork == lapis_model::Artwork::None {
            return Some(Palette::NEUTRAL);
        }
        now.palette(cx)
    }

    /// The page, or for a moment what is left of the one before.
    fn page(&mut self, still: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (view, turns, backwards) = {
            let navigator = self.navigator.read(cx);
            (
                navigator.current().view.clone(),
                navigator.turns(),
                navigator.is_backwards(),
            )
        };
        if self.page.0 != turns {
            let (_, before) = std::mem::replace(&mut self.page, (turns, view.clone()));
            // A page can stay for something else to be on it.
            if before != view {
                // Through several pages at once only the last one is seen to come.
                if self.leaving.is_none() {
                    self.leaving = Some((before, Instant::now()));
                }
                self.arrived = None;
            }
        }
        let shown = |view: AnyView, opacity: f32, below: f32, cx: &App| {
            let page = if draws_all(cx) || !still {
                view.into_any_element()
            } else {
                view.cached(StyleRefinement::default().size_full())
                    .into_any_element()
            };
            div()
                .absolute()
                .left_0()
                .top(px(below))
                .size_full()
                .opacity(opacity)
                .child(page)
                .into_any_element()
        };
        if let Some((before, since)) = &self.leaving {
            let gone = motion::since(*since, PAGE_OUT, Easing::EaseIn, window, cx);
            if gone < 1. {
                return shown(before.clone(), 1. - gone, 0., cx);
            }
            self.leaving = None;
        }
        let arrived = *self.arrived.get_or_insert_with(Instant::now);
        let entered = motion::since(arrived, PAGE_IN, motion::EMPHASIZED_OUT, window, cx);
        // It settles by a few pixels, from above on the way back.
        let away = if backwards { -6. } else { 10. } * (1. - entered);
        shown(view, entered, away, cx)
    }

    /// The panel beside the page, on its way in or out, and the room it leaves.
    fn side_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let all = window.viewport_size().width;
        let (open, width) = {
            let panel = self.panel.read(cx);
            (panel.is_open(), panel.width(all))
        };
        let out = spring(
            "side-panel",
            if open { 1. } else { 0. },
            motion::smooth(),
            window,
            cx,
        );
        let covers = SidePanel::covers(all);
        PageRoom::update(cx, |room| {
            let taken = (side_panel::room(width) * out).round();
            room.right = if covers { px(0.) } else { taken };
            room.covered = if covers { taken } else { px(0.) };
        });
        (out > 0.).then(|| {
            div()
                .absolute()
                .top(px(TOP_BAR))
                .right(px(FLOAT_GAP) - side_panel::away(width) * (1. - out))
                .bottom(px(BAR_ROOM + FLOAT_GAP))
                .w(width)
                .child(inert(self.panel.clone(), !open))
                .into_any_element()
        })
    }

    /// Everything but the full page, which has come `covered` of its way over
    /// it.
    fn behind(&mut self, covered: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let panel = self.side_panel(window, cx);
        let room = PageRoom::get(cx);
        let still = std::mem::replace(&mut self.room, room) == room;
        let page = self.page(still, window, cx);
        if let Some(palette) = Self::palette(cx) {
            self.palette = palette;
        }
        let theme = cx.theme();
        let gap = px(FLOAT_GAP);
        let behind = div()
            .absolute()
            .inset_0()
            .child(Wash::new(self.palette))
            .child(PageTint::new(&self.navigator.read(cx).current().scroll))
            .child(part(1).absolute().inset_0().child(page))
            .children(panel.map(|panel| part(2).absolute().inset_0().child(panel)))
            // After the page, so that it knows how far that is scrolled now.
            .child(part(3).absolute().inset_0().child(self.top_bar.clone()))
            .child(
                part(0)
                    .absolute()
                    .left(gap)
                    .top(gap)
                    .bottom(px(BAR_ROOM) + gap)
                    .w(px(SIDEBAR))
                    .child(kept(self.sidebar.clone(), cx)),
            )
            .child(
                part(4)
                    .absolute()
                    .left(gap)
                    .right(gap)
                    .bottom(gap)
                    .h(px(PLAYER_BAR))
                    .child(kept(self.now_bar.clone(), cx)),
            );
        if covered <= 0. {
            return behind.into_any_element();
        }
        let shade = gpui::black().opacity(0.5 * covered);
        let behind = behind
            .bg(theme.window)
            .child(div().absolute().inset_0().bg(shade));
        with_effect(behind, Effect::new().scale(1. - 0.035 * covered)).into_any_element()
    }

    /// Jumps a little, further in a podcast.
    /// To the page before or after; the full page is one to go back from.
    fn go(&self, forward: bool, cx: &mut Context<Self>) {
        let page = &self.player;
        if page.read(cx).is_open() {
            if !forward {
                page.update(cx, PlayerPage::step_back);
            }
            return;
        }
        self.navigator.update(cx, |it, cx| {
            if forward {
                it.go_forward(cx);
            } else {
                it.go_back(cx);
            }
        });
    }

    fn leap(&mut self, back: bool, cx: &mut Context<Self>) {
        let is_episode = services(cx).playback.read(cx).episode().is_some();
        let by = if is_episode {
            now_bar::LEAP
        } else {
            keys::STEP
        };
        now_bar::leap(by, back, cx);
    }
}

/// A view that keeps its last picture until it is told of a change. The tools
/// that look at components need every view drawn every time.
fn kept<V: Render>(view: Entity<V>, cx: &App) -> AnyElement {
    if draws_all(cx) {
        view.into_any_element()
    } else {
        view.cached(StyleRefinement::default().size_full())
            .into_any_element()
    }
}

#[cfg(feature = "devtools")]
fn draws_all(cx: &App) -> bool {
    lapis_devtools::watches_components(cx)
}

#[cfg(not(feature = "devtools"))]
fn draws_all(_cx: &App) -> bool {
    false
}

/// A part of the window that Tab walks through as a whole. They are drawn in
/// another order than the one they are read in.
fn part(place: isize) -> Div {
    div().tab_group().tab_index(place)
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(feature = "devtools")]
        lapis_devtools::begin_frame(window, cx);

        // What had the focus may be gone, and the keys have to land somewhere.
        if window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        // Nothing of the rest is seen while the full page rests, so nothing of
        // it is drawn.
        let uncovered = self.player.read(cx).uncovered();
        let behind = uncovered.map(|back| self.behind(back, window, cx));
        let theme = cx.theme();
        let root = div()
            .id("shell")
            .relative()
            .size_full()
            .overflow_hidden()
            // A press on nothing in particular takes the focus from a field.
            .track_focus(&self.focus)
            .key_context(keys::SHELL)
            .bg(theme.window)
            .text_color(theme.text)
            .text_size(theme.text_body)
            .font(theme.font())
            .on_action(cx.listener(|this, _: &GoBack, _, cx| this.go(false, cx)))
            .on_action(cx.listener(|this, _: &GoForward, _, cx| this.go(true, cx)))
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                player::leave(cx);
                this.top_bar
                    .update(cx, |top_bar, cx| top_bar.focus_search(window, cx));
            }))
            .on_action(|_: &PlayPause, _, cx| services(cx).playback.read(cx).toggle(cx))
            .on_action(|_: &Previous, _, cx| now_bar::player(cx).previous())
            .on_action(|_: &Next, _, cx| now_bar::player(cx).next())
            .on_action(|_: &VolumeUp, _, cx| now_bar::turn_volume(keys::VOLUME_STEP, cx))
            .on_action(|_: &VolumeDown, _, cx| now_bar::turn_volume(-keys::VOLUME_STEP, cx))
            .on_action(cx.listener(|this, _: &Like, window, cx| {
                this.now_bar.update(cx, |bar, cx| bar.like(window, cx));
            }))
            .on_action(|_: &DesktopLyrics, _, cx| {
                now_bar::toggle_desktop_lyrics(cx);
            })
            .on_action(|_: &OpenPlayer, _, cx| player::toggle(cx))
            // Whoever is closer to the focus has had it before.
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                let page = &this.player;
                if event.keystroke.key == "escape" && page.update(cx, PlayerPage::step_back) {
                    cx.stop_propagation();
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleQueue, _, cx| {
                let page = &this.player;
                if page.read(cx).is_open() {
                    page.update(cx, |page, cx| page.toggle_sheet(Sheet::Queue, cx));
                } else {
                    this.panel.update(cx, |panel, cx| panel.toggle_queue(cx));
                }
            }))
            .on_action(|_: &OpenSettings, _, cx| settings::open(cx))
            .on_action(cx.listener(|this, _: &LeapBack, _, cx| this.leap(true, cx)))
            .on_action(cx.listener(|this, _: &LeapOn, _, cx| this.leap(false, cx)))
            .capture_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                let MouseButton::Navigate(direction) = event.button else {
                    return;
                };
                this.go(direction == NavigationDirection::Forward, cx);
            }))
            .children(behind)
            .child(inert(self.player.clone(), !self.player.read(cx).is_open()))
            .child(self.settings.clone())
            .child(dialogs::layer(cx))
            .child(self.login.clone())
            .child(ToastLayer::new())
            .child(TextSelectionLayer)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .child(WindowControls::new(px(TOP_BAR))),
            )
            // Whichever menu or panel is open, above everything else.
            .child(FloatLayer::new());
        #[cfg(feature = "devtools")]
        let root = root.children(lapis_devtools::overlay(cx));
        // Beside the shell, so that none of its keys count while it is there.
        let all = div()
            .relative()
            .size_full()
            .child(root)
            .child(self.onboarding.clone());
        ComponentUse::new(&META).tag(all)
    }
}
