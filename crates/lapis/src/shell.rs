use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, IntoElement, KeyBinding, MouseButton,
    MouseDownEvent, NavigationDirection, Render, StyleRefinement, Subscription, Window, actions,
    div, prelude::*, px,
};
use lapis_ui::metrics::{BAR_ROOM, FLOAT_GAP, PLAYER_BAR, SIDEBAR, TOP_BAR};
use lapis_ui::{
    ActiveTheme, ComponentMeta, ComponentUse, FloatLayer, Palette, ToastLayer, Wash,
    WindowControls, component_meta, motion,
};

use crate::artwork;
use crate::login::LoginLayer;
use crate::navigator::{self, Navigator};
use crate::now_bar::NowBar;
use crate::playback::Turned;
use crate::route::Route;
use crate::services::services;
use crate::sidebar::Sidebar;
use crate::top_bar::TopBar;

static META: ComponentMeta = component_meta!("Shell");

actions!(lapis, [GoBack, GoForward, FocusSearch, OpenSettings]);

/// The frame of the main window. The page fills all of it; the sidebar, the
/// capsules of the top bar and the player bar are glass floating over it.
pub struct Shell {
    navigator: Entity<Navigator>,
    /// Takes the keyboard focus when the user presses on nothing in particular.
    focus: FocusHandle,
    sidebar: Entity<Sidebar>,
    top_bar: Entity<TopBar>,
    now_bar: Entity<NowBar>,
    login: Entity<LoginLayer>,
    /// The colours of what plays, or of what played before until those arrive.
    palette: Palette,
    _watching: [Subscription; 6],
}

/// Call once; the keys work in every window that shows the shell.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("alt-left", GoBack, None),
        KeyBinding::new("alt-right", GoForward, None),
        KeyBinding::new("ctrl-k", FocusSearch, None),
        KeyBinding::new("ctrl-,", OpenSettings, None),
    ]);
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
        engine.player().set_window(window.is_window_active(), false);
        engine.set_display_scale(window.scale_factor());
        Self {
            sidebar: cx.new(|cx| Sidebar::new(navigator.clone(), cx)),
            top_bar: cx.new(|cx| TopBar::new(navigator.clone(), window, cx)),
            now_bar: cx.new(NowBar::new),
            login: cx.new(LoginLayer::new),
            _watching: [
                // Without a focus no key would arrive anywhere.
                cx.on_focus_lost(window, |this, window, cx| {
                    let around = window.focus_lost_restore_target(cx);
                    around.unwrap_or(this.focus.clone()).focus(window, cx);
                }),
                cx.observe(&navigator, |_, _, cx| cx.notify()),
                cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify()),
                // The colours of the playing cover arrive with the cover.
                cx.observe(&artwork, |_, _, cx| cx.notify()),
                cx.observe_window_activation(window, |_, window, cx| {
                    let is_active = window.is_window_active();
                    services(cx).engine.player().set_window(is_active, false);
                }),
                cx.observe_window_bounds(window, |_, window, cx| {
                    let scale = window.scale_factor();
                    services(cx).engine.set_display_scale(scale);
                }),
            ],
            navigator,
            focus,
            palette: Palette::NEUTRAL,
        }
    }

    /// The colours of what plays.
    fn palette(cx: &App) -> Option<Palette> {
        match services(cx).playback.read(cx).song() {
            Some(song) => artwork::palette(&song.album.artwork, song.album.id.0, cx),
            None => Some(Palette::NEUTRAL),
        }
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

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(feature = "devtools")]
        lapis_devtools::begin_frame(window, cx);

        let (page, turns, backwards) = {
            let navigator = self.navigator.read(cx);
            (
                navigator.current().view.clone(),
                navigator.turns(),
                navigator.is_backwards(),
            )
        };
        // A page fades in and settles by a few pixels, from above on the way back.
        let entered = motion::entrance(("page", turns), Default::default(), window, cx);
        let away = if backwards { -6. } else { 10. } * (1. - entered);
        let page = if draws_all(cx) {
            page.into_any_element()
        } else {
            page.cached(StyleRefinement::default().size_full())
                .into_any_element()
        };

        if let Some(palette) = Self::palette(cx) {
            self.palette = palette;
        }
        let theme = cx.theme();
        let gap = px(FLOAT_GAP);
        let root = div()
            .id("shell")
            .relative()
            .size_full()
            .overflow_hidden()
            // A press on nothing in particular takes the focus from a field.
            .track_focus(&self.focus)
            .bg(theme.window)
            .text_color(theme.text)
            .text_size(theme.text_body)
            .font(theme.font())
            .on_action(cx.listener(|this, _: &GoBack, _, cx| {
                this.navigator.update(cx, |it, cx| it.go_back(cx));
            }))
            .on_action(|_: &OpenSettings, _, cx| navigator::go(Route::Settings, cx))
            .on_action(cx.listener(|this, _: &GoForward, _, cx| {
                this.navigator.update(cx, |it, cx| it.go_forward(cx));
            }))
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                this.top_bar
                    .update(cx, |top_bar, cx| top_bar.focus_search(window, cx));
            }))
            .capture_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                let MouseButton::Navigate(direction) = event.button else {
                    return;
                };
                this.navigator.update(cx, |it, cx| match direction {
                    NavigationDirection::Back => it.go_back(cx),
                    NavigationDirection::Forward => it.go_forward(cx),
                });
            }))
            .child(Wash::new(self.palette))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(away))
                    .size_full()
                    .opacity(entered)
                    .child(page),
            )
            // After the page, so that it knows how far that is scrolled now.
            .child(self.top_bar.clone())
            .child(
                div()
                    .absolute()
                    .left(gap)
                    .top(gap)
                    .bottom(px(BAR_ROOM) + gap)
                    .w(px(SIDEBAR))
                    .child(kept(self.sidebar.clone(), cx)),
            )
            .child(
                div()
                    .absolute()
                    .left(gap)
                    .right(gap)
                    .bottom(gap)
                    .h(px(PLAYER_BAR))
                    .child(kept(self.now_bar.clone(), cx)),
            )
            .child(self.login.clone())
            .child(ToastLayer::new())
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
        ComponentUse::new(&META).tag(root)
    }
}
