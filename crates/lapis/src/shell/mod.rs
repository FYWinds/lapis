pub mod account;
pub mod installed;
pub mod navigator;
pub mod parts;
pub mod route;
pub mod side_panel;
pub mod sidebar;
pub mod top_bar;

use gpui::{
    Context, Entity, FocusHandle, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    NavigationDirection, Render, Subscription, Window, div, prelude::*, px,
};
use gpui_base::TextSelectionLayer;
use lapis_ui::metrics::TOP_BAR;
use lapis_ui::{ComponentMeta, ComponentUse, FloatLayer, ToastLayer, component_meta};

use crate::app::keys::{
    self, FocusSearch, GoBack, GoForward, Like, OpenPlayer, OpenSettings, ScaleBack, ScaleDown,
    ScaleUp, ToggleQueue,
};
use crate::app::place;
use crate::app::scale::{self, Turn};
use crate::desktop;
use crate::dialogs;
use crate::login::LoginLayer;
use crate::onboarding::Onboarding;
use crate::player::{self, PlayerPage, Sheet};
use crate::playing::transport;
use crate::seams;
use crate::search;
use crate::services::services;
use crate::settings::{self, SettingsLayer};
use crate::shell::parts::Parts;
use crate::shell::route::Route;

static META: ComponentMeta = component_meta!("Shell");

/// The main window: its parts, what can cover them, and the keys for all of it.
pub struct Shell {
    parts: Parts,
    /// Takes the keyboard focus when the user presses on nothing in particular.
    focus: FocusHandle,
    settings: Entity<SettingsLayer>,
    login: Entity<LoginLayer>,
    onboarding: Entity<Onboarding>,
    _watching: [Subscription; 5],
}

impl Shell {
    pub fn new(route: Route, window: &mut Window, cx: &mut Context<Self>) -> Self {
        lapis_ui::set_title_bar(window, px(TOP_BAR), cx);
        let navigator = navigator::install(route, window, cx);
        let focus = cx.focus_handle();
        // The keys have to land somewhere from the start.
        window.focus(&focus, cx);
        let settings = services(cx).settings.clone();
        let engine = &services(cx).engine;
        engine.set_display_scale(window.display_scale_factor());
        scale::follow(window, cx);
        place::begin(window, cx);
        desktop::tell_player(cx);
        let parts = Parts::new(navigator, window, cx);
        // There is one of each to turn to.
        parts.sidebar.update(cx, |_, cx| installed::set(cx));
        parts.panel.update(cx, |_, cx| installed::set(cx));
        parts.player.update(cx, |_, cx| installed::set(cx));
        let search = parts.top_bar.read(cx).search_panel().clone();
        search::install(&search, cx);
        Self {
            _watching: [
                // Without a focus no key would arrive anywhere.
                cx.on_focus_lost(window, |this, window, cx| {
                    let around = window.focus_lost_restore_target(cx);
                    around.unwrap_or(this.focus.clone()).focus(window, cx);
                }),
                cx.observe_window_activation(window, |_, _, cx| desktop::tell_player(cx)),
                cx.observe_window_bounds(window, |_, window, cx| {
                    scale::follow(window, cx);
                    place::follow(window, cx);
                    let scale = window.display_scale_factor();
                    services(cx).engine.set_display_scale(scale);
                    desktop::logo::rescaled(scale, cx);
                }),
                cx.observe_window_display(window, |_, window, cx| {
                    scale::follow(window, cx);
                    place::follow(window, cx);
                }),
                cx.observe_in(&settings, window, |_, _, window, cx| {
                    scale::follow(window, cx);
                }),
            ],
            parts,
            settings: cx.new(|cx| SettingsLayer::new(window, cx)),
            login: cx.new(LoginLayer::new),
            onboarding: cx.new(|cx| Onboarding::new(window, cx)),
            focus,
        }
    }

    /// To the page before or after; the full page is one to go back from.
    fn go(&self, forward: bool, cx: &mut Context<Self>) {
        let page = &self.parts.player;
        if page.read(cx).is_open() {
            if !forward {
                page.update(cx, PlayerPage::step_back);
            }
            return;
        }
        self.parts.navigator.update(cx, |it, cx| {
            if forward {
                it.go_forward(cx);
            } else {
                it.go_back(cx);
            }
        });
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        seams::begin_frame(window, cx);

        // What had the focus may be gone, and the keys have to land somewhere.
        if window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        let parts = self.parts.draw(window, cx);
        let root = transport::on_keys(parts::ground(cx))
            .id("shell")
            // A press on nothing in particular takes the focus from a field.
            .track_focus(&self.focus)
            .key_context(keys::SHELL)
            .on_action(cx.listener(|this, _: &GoBack, _, cx| this.go(false, cx)))
            .on_action(cx.listener(|this, _: &GoForward, _, cx| this.go(true, cx)))
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                player::leave(cx);
                this.parts
                    .top_bar
                    .update(cx, |top_bar, cx| top_bar.focus_search(window, cx));
            }))
            .on_action(cx.listener(|this, _: &Like, window, cx| {
                this.parts
                    .now_bar
                    .update(cx, |bar, cx| bar.like(window, cx));
            }))
            .on_action(|_: &OpenPlayer, _, cx| player::toggle(cx))
            // Whoever is closer to the focus has had it before.
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                let page = &this.parts.player;
                if event.keystroke.key == "escape" && page.update(cx, PlayerPage::step_back) {
                    cx.stop_propagation();
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleQueue, _, cx| {
                let page = &this.parts.player;
                if page.read(cx).is_open() {
                    page.update(cx, |page, cx| page.toggle_sheet(Sheet::Queue, cx));
                } else {
                    this.parts
                        .panel
                        .update(cx, |panel, cx| panel.toggle_queue(cx));
                }
            }))
            .on_action(|_: &OpenSettings, _, cx| settings::open(cx))
            .capture_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                let MouseButton::Navigate(direction) = event.button else {
                    return;
                };
                this.go(direction == NavigationDirection::Forward, cx);
            }))
            .child(parts)
            .child(self.settings.clone())
            .child(dialogs::layer(cx))
            .child(self.login.clone())
            .child(ToastLayer::new())
            .child(TextSelectionLayer)
            .child(parts::window_controls())
            // Whichever menu or panel is open, above everything else.
            .child(FloatLayer::new())
            .children(seams::overlay(cx));
        // Beside the shell, so that none of its keys count while it is there.
        let all = div()
            .relative()
            .size_full()
            .key_context(keys::WINDOW)
            .on_action(|_: &ScaleUp, _, cx| scale::turn(Turn::Up, cx))
            .on_action(|_: &ScaleDown, _, cx| scale::turn(Turn::Down, cx))
            .on_action(|_: &ScaleBack, _, cx| scale::turn(Turn::Back, cx))
            .child(root)
            .child(self.onboarding.clone());
        ComponentUse::new(&META).tag(all)
    }
}
