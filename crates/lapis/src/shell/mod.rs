pub mod account;
pub mod installed;
pub mod navigator;
pub mod parts;
pub mod route;
pub mod side_panel;
pub mod sidebar;
pub mod top_bar;

use std::time::Duration;

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, NavigationDirection, Render, Subscription, Task, Window, div, prelude::*, px,
};
use gpui_base::TextSelectionLayer;
use lapis_ui::metrics::TOP_BAR;
use lapis_ui::{
    ComponentMeta, ComponentUse, FloatLayer, PageRoom, ToastLayer, clipboard, component_meta,
};

use crate::app::keys::{
    self, FocusSearch, GoBack, GoForward, Like, OpenPlayer, OpenSettings, ScaleBack, ScaleDown,
    ScaleUp, ToggleQueue,
};
use crate::app::scale::{self, Turn};
use crate::app::{debug_panel, memory, place};
use crate::data::artwork::ArtworkCache;
use crate::desktop;
use crate::dialogs;
use crate::login::{self, LoginLayer};
use crate::lyrics::capsule;
use crate::messages::MessagesPanel;
use crate::onboarding::{self, Onboarding};
use crate::player::{self, PlayerPage, Sheet};
use crate::playing::transport;
use crate::seams;
use crate::search;
use crate::services::services;
use crate::settings::{self, SettingsLayer};
use crate::shell::parts::Parts;
use crate::shell::route::Route;
use crate::song_list;

static META: ComponentMeta = component_meta!("Shell");

/// How long the window has to be hidden before pictures are freed.
const REST: Duration = Duration::from_secs(60);

fn fit_pictures(window: &Window, cx: &mut App) {
    let artwork = services(cx).artwork.clone();
    artwork.update(cx, |artwork, _| artwork.fit(window));
}

/// The main window: its parts, the layers above them, and the window-wide keys.
pub struct Shell {
    parts: Parts,
    /// Takes the keyboard focus when the user clicks empty space.
    focus: FocusHandle,
    messages: Entity<MessagesPanel>,
    settings: Entity<SettingsLayer>,
    login: Entity<LoginLayer>,
    onboarding: Entity<Onboarding>,
    /// Frees memory once the window has been hidden for a while.
    resting: Task<()>,
    _watching: [Subscription; 9],
}

impl Shell {
    pub fn new(route: Route, window: &mut Window, cx: &mut Context<Self>) -> Self {
        lapis_ui::set_title_bar(window, px(TOP_BAR), cx);
        let navigator = navigator::install(route, window, cx);
        let focus = cx.focus_handle();
        // Key events need a focused element from the start.
        window.focus(&focus, cx);
        let settings = services(cx).settings.clone();
        let engine = &services(cx).engine;
        engine.set_display_scale(window.display_scale_factor());
        scale::follow(window, cx);
        place::begin(window, cx);
        fit_pictures(window, cx);
        desktop::tell_player(cx);
        let parts = Parts::new(navigator, window, cx);
        // Only one of each exists, so make them available globally.
        parts.sidebar.update(cx, |_, cx| installed::set(cx));
        parts.panel.update(cx, |_, cx| installed::set(cx));
        parts.player.update(cx, |_, cx| installed::set(cx));
        let search = parts.top_bar.read(cx).search_panel().clone();
        search::install(&search, cx);
        let settings_layer = cx.new(|cx| SettingsLayer::new(window, cx));
        let login = cx.new(LoginLayer::new);
        let onboarding = cx.new(|cx| Onboarding::new(window, cx));
        let mut this = Self {
            _watching: [
                // Key events are not delivered while nothing has the focus.
                cx.on_focus_lost(window, |this, window, cx| {
                    let around = window.focus_lost_restore_target(cx);
                    around.unwrap_or(this.focus.clone()).focus(window, cx);
                }),
                cx.observe_window_activation(window, |_, _, cx| desktop::tell_player(cx)),
                cx.observe_window_bounds(window, |_, window, cx| {
                    scale::follow(window, cx);
                    debug_panel::make_room(window, cx);
                    place::follow(window, cx);
                    fit_pictures(window, cx);
                    let scale = window.display_scale_factor();
                    services(cx).engine.set_display_scale(scale);
                    desktop::logo::rescaled(scale, cx);
                }),
                cx.observe_window_display(window, |_, window, cx| {
                    scale::follow(window, cx);
                    place::follow(window, cx);
                }),
                cx.observe_window_visibility(window, |this, visibility, _, cx| {
                    let is_visible = visibility.is_visible();
                    let messages = this.messages.clone();
                    messages.update(cx, |it, cx| it.set_window_seen(is_visible, cx));
                    this.resting = if is_visible {
                        Task::ready(())
                    } else {
                        let artwork = services(cx).artwork.clone();
                        cx.spawn(async move |_, cx| {
                            cx.background_executor().timer(REST).await;
                            artwork.update(cx, ArtworkCache::rest);
                            cx.background_spawn(async { memory::give_back() }).await;
                        })
                    };
                }),
                cx.observe_in(&settings, window, |_, _, window, cx| {
                    scale::follow(window, cx);
                }),
                cx.observe(&settings_layer, |this, _, cx| this.cover_pages(cx)),
                cx.observe(&login, |this, _, cx| this.cover_pages(cx)),
                cx.observe(&onboarding, |this, _, cx| this.cover_pages(cx)),
            ],
            messages: cx.new(|cx| MessagesPanel::new(&parts.player, cx)),
            parts,
            settings: settings_layer,
            login,
            onboarding,
            focus,
            resting: Task::ready(()),
        };
        this.cover_pages(cx);
        this
    }

    /// Hides the lyric island while a layer covers the pages.
    fn cover_pages(&mut self, cx: &mut Context<Self>) {
        let is_covered = settings::is_open(cx) || login::is_open(cx) || onboarding::is_open(cx);
        let capsule = &self.parts.capsule;
        capsule.update(cx, |capsule, cx| capsule.set_covered(is_covered, cx));
    }

    /// Goes to the next or previous page. While the full player page is open,
    /// going back steps back within it and going forward does nothing.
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

        // The focused element may be gone, and key events need one.
        if window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        // Not in `Parts::draw`, because the preview in the first-run setup draws
        // other parts with a temporary `PageRoom`.
        let foot = capsule::foot(cx);
        let island = if self.parts.player.read(cx).is_open() {
            px(0.)
        } else {
            self.parts.capsule.read(cx).room(cx)
        };
        PageRoom::update(cx, |room| (room.island, room.foot) = (island, foot));
        let parts = self.parts.draw(window, cx);
        let root = transport::on_keys(parts::ground(cx))
            .id("shell")
            // A click on empty space takes the focus away from a text field.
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
            // Elements closer to the focus handle the key first.
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                if matches!(&*key.key, "up" | "down")
                    && !key.modifiers.modified()
                    && song_list::enter(key.key == "down", window, cx)
                {
                    return cx.stop_propagation();
                }
                let page = &this.parts.player;
                let messages = &this.messages;
                if event.keystroke.key == "escape"
                    && (messages.update(cx, |it, cx| it.step_back(window, cx))
                        || page.update(cx, PlayerPage::step_back))
                {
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
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .capture_any_mouse_down({
                        let messages = self.messages.clone();
                        move |event, window, cx| {
                            messages
                                .update(cx, |it, cx| it.press_behind(event.position, window, cx));
                        }
                    })
                    .child(parts),
            )
            .child(self.messages.clone())
            .child(self.settings.clone())
            .child(dialogs::layer(cx))
            .child(self.login.clone())
            .child(ToastLayer::new())
            .child(TextSelectionLayer)
            .child(parts::window_controls())
            // Open menus and popovers go above everything else.
            .child(FloatLayer::new())
            .children(seams::overlay(cx));
        // The onboarding is a sibling of the shell, so that the shell's keys are
        // inactive while it is open.
        let all = clipboard::serve_selection(div(), cx)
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
