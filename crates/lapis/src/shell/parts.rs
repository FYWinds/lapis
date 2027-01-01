//! The parts of the main window: the page, the bars and side panel above it, and
//! the full player page on top.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, AnyView, App, Context, Div, Effect, Entity, IntoElement, Render, StyleRefinement,
    Subscription, Window, div, prelude::*, px, with_effect,
};
use gpui_base::{Easing, spring};
use lapis_ui::metrics::{BAR_ROOM, FLOAT_GAP, PLAYER_BAR, SIDEBAR, TOP_BAR};
use lapis_ui::{
    ActiveTheme, PageRoom, PageTint, Palette, Wash, WindowControls, inert, motion, window_size,
};

use crate::lyrics::capsule::Capsule;
use crate::player::PlayerPage;
use crate::playing::now::Now;
use crate::playing::now_bar::NowBar;
use crate::playing::playback::Turned;
use crate::seams;
use crate::services::services;
use crate::shell::navigator::Navigator;
use crate::shell::side_panel::{self, SidePanel};
use crate::shell::sidebar::Sidebar;
use crate::shell::top_bar::TopBar;

/// Fade-out duration of the previous page.
const PAGE_OUT: Duration = Duration::from_millis(80);
/// Fade-in duration of the next page.
const PAGE_IN: Duration = Duration::from_millis(300);

/// The page fills the whole window. The sidebar, the top bar capsules and the
/// player bar are glass floating above it.
pub struct Parts {
    pub navigator: Entity<Navigator>,
    pub sidebar: Entity<Sidebar>,
    pub top_bar: Entity<TopBar>,
    pub capsule: Entity<Capsule>,
    pub now_bar: Entity<NowBar>,
    pub panel: Entity<SidePanel>,
    pub player: Entity<PlayerPage>,
    /// The current page with the navigator's `turns` count, and the previous
    /// page while it fades out.
    page: (usize, AnyView),
    leaving: Option<(AnyView, Instant)>,
    /// When the current page started to fade in.
    arrived: Option<Instant>,
    /// The space the side panel left for the page in the last frame.
    room: PageRoom,
    /// Colors of the current track, or of the previous one until they have
    /// loaded.
    palette: Palette,
    _watching: [Subscription; 4],
}

impl Parts {
    /// The view that creates the parts is redrawn whenever they change.
    pub fn new<T: 'static>(
        navigator: Entity<Navigator>,
        window: &mut Window,
        cx: &mut Context<T>,
    ) -> Self {
        let playback = services(cx).playback.clone();
        let artwork = services(cx).artwork.clone();
        let panel = cx.new(SidePanel::new);
        let now_bar = cx.new(|cx| NowBar::new(panel.clone(), window, cx));
        let controls = now_bar.read(cx).controls().clone();
        let player = cx.new(|cx| {
            let (bar, panel) = (now_bar.clone(), panel.clone());
            PlayerPage::new(navigator.clone(), bar, panel, controls, window, cx)
        });
        let page = navigator.read(cx);
        Self {
            page: (page.turns(), page.current().view.clone()),
            leaving: None,
            arrived: None,
            room: PageRoom::get(cx),
            palette: Palette::NEUTRAL,
            sidebar: cx.new(|cx| Sidebar::new(navigator.clone(), cx)),
            top_bar: cx.new(|cx| TopBar::new(navigator.clone(), window, cx)),
            capsule: cx.new(Capsule::new),
            now_bar,
            player,
            _watching: [
                cx.observe(&navigator, |_, _, cx| cx.notify()),
                cx.observe(&panel, |_, _, cx| cx.notify()),
                cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify()),
                // The current track's colors are available once its cover has
                // loaded.
                cx.observe(&artwork, |_, _, cx| cx.notify()),
            ],
            panel,
            navigator,
        }
    }

    /// Draws all parts, from bottom to top.
    pub fn draw(&mut self, window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
        // Once the full player page is completely open it hides everything
        // else, so the rest is not drawn.
        let player = self.player.read(cx);
        let (uncovered, is_open) = (player.uncovered(), player.is_open());
        let behind = uncovered.map(|back| self.behind(back, window, cx));
        div()
            .absolute()
            .inset_0()
            .children(behind)
            .child(inert(self.player.clone(), !is_open))
    }

    /// Colors of the current track. `None` until its cover has loaded.
    fn palette(cx: &App) -> Option<Palette> {
        if services(cx).playback.read(cx).track().is_none() {
            return Some(Palette::NEUTRAL);
        }
        let now = Now::get(cx)?;
        // A track without a cover gets neutral colors, not those of the
        // previous track or of a generated cover.
        if now.artwork == lapis_model::Artwork::None {
            return Some(Palette::NEUTRAL);
        }
        now.palette(cx)
    }

    /// The current page, or the previous one while it fades out.
    fn page(&mut self, still: bool, window: &mut Window, cx: &mut App) -> AnyElement {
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
            // The view can stay the same across a page change.
            if before != view {
                // If pages change again during the fade-out, only the last one
                // fades in.
                if self.leaving.is_none() {
                    self.leaving = Some((before, Instant::now()));
                }
                self.arrived = None;
            }
        }
        let draws_all = seams::draws_all(window, cx) || !still;
        let shown = |view: AnyView, opacity: f32, below: f32| {
            let page = if draws_all {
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
                return shown(before.clone(), 1. - gone, 0.);
            }
            self.leaving = None;
        }
        let arrived = *self.arrived.get_or_insert_with(Instant::now);
        let entered = motion::since(arrived, PAGE_IN, motion::EMPHASIZED_OUT, window, cx);
        // Slides in by a few pixels, from above when going back.
        let away = if backwards { -6. } else { 10. } * (1. - entered);
        shown(view, entered, away)
    }

    /// The side panel with its open and close animation. Also updates the space
    /// left for the page.
    fn side_panel(&mut self, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let all = window_size(window, cx).width;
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
        let taken = (side_panel::room(width) * out).round();
        let (right, covered) = if covers {
            (px(0.), taken)
        } else {
            (taken, px(0.))
        };
        PageRoom::set_side(cx, right, covered);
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

    /// Everything behind the full player page. `covered` is how far that page
    /// has opened, from 0 to 1.
    fn behind(&mut self, covered: f32, window: &mut Window, cx: &mut App) -> AnyElement {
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
            .child(part(4).absolute().inset_0().child(if still {
                kept(self.capsule.clone(), window, cx)
            } else {
                self.capsule.clone().into_any_element()
            }))
            .children(panel.map(|panel| part(2).absolute().inset_0().child(panel)))
            // After the page, so that the top bar sees the current scroll
            // position.
            .child(part(3).absolute().inset_0().child(self.top_bar.clone()))
            .child(
                part(0)
                    .absolute()
                    .left(gap)
                    .top(gap)
                    .bottom(px(BAR_ROOM) + gap)
                    .w(px(SIDEBAR))
                    .child(kept(self.sidebar.clone(), window, cx)),
            )
            .child(
                part(5)
                    .absolute()
                    .left(gap)
                    .right(gap)
                    .bottom(gap)
                    .h(px(PLAYER_BAR))
                    .child(kept(self.now_bar.clone(), window, cx)),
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
}

/// The root element of the window, with its background and text defaults.
pub fn ground(cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .relative()
        .size_full()
        .overflow_hidden()
        .bg(theme.window)
        .text_color(theme.text)
        .text_size(theme.text_body)
        .font(theme.font())
}

/// The window buttons in the top right corner.
pub fn window_controls() -> Div {
    div()
        .absolute()
        .top_0()
        .right_0()
        .child(WindowControls::new(px(TOP_BAR)))
}

/// Caches a view until it is notified. The devtools that inspect components need
/// every view drawn in every frame.
fn kept<V: Render>(view: Entity<V>, window: &Window, cx: &App) -> AnyElement {
    if seams::draws_all(window, cx) {
        view.into_any_element()
    } else {
        view.cached(StyleRefinement::default().size_full())
            .into_any_element()
    }
}

/// A part of the window that forms one Tab group. The parts are drawn in a
/// different order than Tab visits them.
fn part(place: isize) -> Div {
    div().tab_group().tab_index(place)
}
