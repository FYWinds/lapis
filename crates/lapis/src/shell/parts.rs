//! What the main window is made of: the page, the bars and the panel over it,
//! and the full page of what plays over those.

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

/// How long the page before takes to be gone.
const PAGE_OUT: Duration = Duration::from_millis(80);
/// And how long the next one takes to be there.
const PAGE_IN: Duration = Duration::from_millis(300);

/// The page fills all of the window; the sidebar, the capsules of the top bar
/// and the player bar are glass floating over it.
pub struct Parts {
    pub navigator: Entity<Navigator>,
    pub sidebar: Entity<Sidebar>,
    pub top_bar: Entity<TopBar>,
    pub now_bar: Entity<NowBar>,
    pub panel: Entity<SidePanel>,
    pub player: Entity<PlayerPage>,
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
    _watching: [Subscription; 4],
}

impl Parts {
    /// Whoever draws them is drawn again with them.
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
            now_bar,
            player,
            _watching: [
                cx.observe(&navigator, |_, _, cx| cx.notify()),
                cx.observe(&panel, |_, _, cx| cx.notify()),
                cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify()),
                // The colours of the playing cover arrive with the cover.
                cx.observe(&artwork, |_, _, cx| cx.notify()),
            ],
            panel,
            navigator,
        }
    }

    /// All of them, from below to above.
    pub fn draw(&mut self, window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
        // Nothing of the rest is seen while the full page rests, so nothing of
        // it is drawn.
        let player = self.player.read(cx);
        let (uncovered, is_open) = (player.uncovered(), player.is_open());
        let behind = uncovered.map(|back| self.behind(back, window, cx));
        div()
            .absolute()
            .inset_0()
            .children(behind)
            .child(inert(self.player.clone(), !is_open))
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
            let page = if seams::draws_all(cx) || !still {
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
}

/// What the window is as a whole, below everything in it.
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

/// The buttons of the window, in their corner.
pub fn window_controls() -> Div {
    div()
        .absolute()
        .top_0()
        .right_0()
        .child(WindowControls::new(px(TOP_BAR)))
}

/// A view that keeps its last picture until it is told of a change. The tools
/// that look at components need every view drawn every time.
fn kept<V: Render>(view: Entity<V>, cx: &App) -> AnyElement {
    if seams::draws_all(cx) {
        view.into_any_element()
    } else {
        view.cached(StyleRefinement::default().size_full())
            .into_any_element()
    }
}

/// A part of the window that Tab walks through as a whole. They are drawn in
/// another order than the one they are read in.
fn part(place: isize) -> Div {
    div().tab_group().tab_index(place)
}
