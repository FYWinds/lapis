//! Starting and closing the app, notifications and the network connection.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FontWeight, IntoElement, SharedString,
    Task, Window, div, prelude::*, px,
};
use gpui_base::input::InputEvent;
use lapis_model::ErrorKind;
use lapis_store::settings::{CloseButton, Proxy, ProxyMode, ProxyProtocol, Secret};
use lapis_ui::{ActiveTheme, Icon, IconName, InputState, Segmented, TextField};

use super::item::{Group, Item, Setting, setting};
use super::parts::{self, busy, button};
use super::{Shows, reset_all, reveal};
use crate::desktop::autostart::{self, Autostart};
use crate::engine::is_proxy;
use crate::onboarding;
use crate::services::services;
use crate::text::{Say, common, settings_system as text};

/// Text is applied after this long without typing.
const TYPED: Duration = Duration::from_millis(700);

const MODES: [(ProxyMode, Say); 3] = [
    (ProxyMode::System, common::follow_system),
    (ProxyMode::None, text::proxy_none),
    (ProxyMode::Custom, text::proxy_custom),
];
const PROTOCOLS: [(ProxyProtocol, &str); 2] = [
    (ProxyProtocol::Http, "HTTP"),
    (ProxyProtocol::Socks5, "SOCKS5"),
];

pub struct Content {
    proxy: Form,
}

/// The proxy form. Its values are only applied once they are a valid proxy: an
/// incomplete one would block all network access.
struct Form {
    is_open: bool,
    protocol: ProxyProtocol,
    host: Entity<InputState>,
    port: Entity<InputState>,
    user: Entity<InputState>,
    password: Entity<InputState>,
    /// The proxy setting as last seen by the form.
    known: Proxy,
    bad_host: Option<&'static str>,
    bad_port: Option<&'static str>,
    trial: Trial,
    writing: Task<()>,
}

enum Trial {
    None,
    Running { _task: Task<()> },
    Works(Duration),
    Fails(&'static str),
}

impl Content {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut field = |hint: &'static str, cx: &mut Context<Self>| {
            let field = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
            cx.subscribe(&field, |this: &mut Self, field, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.typed(&field, cx);
                }
            })
            .detach();
            field
        };
        let (host, port) = (field("127.0.0.1", cx), field("7890", cx));
        let (user, password) = (field("", cx), field("", cx));
        password.update(cx, |password, cx| password.set_masked(true, window, cx));

        let settings = services(cx).settings.clone();
        cx.observe_in(&settings, window, |this, _, window, cx| {
            this.follow(window, cx);
        })
        .detach();
        cx.observe_global::<Autostart>(|_, cx| cx.notify()).detach();
        cx.observe_window_activation(window, |_, window, cx| {
            // The user may have changed autostart in the Task Manager.
            if window.is_window_active() && super::is_open(cx) {
                autostart::look(cx);
            }
        })
        .detach();
        let mut this = Self {
            proxy: Form {
                is_open: false,
                protocol: ProxyProtocol::Http,
                host,
                port,
                user,
                password,
                known: Proxy::default(),
                bad_host: None,
                bad_port: None,
                trial: Trial::None,
                writing: Task::ready(()),
            },
        };
        this.follow(window, cx);
        this
    }

    /// Updates the form if the setting was changed elsewhere.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = parts::now(cx).proxy.clone();
        let form = &mut self.proxy;
        if now == form.known {
            return;
        }
        let texts = [
            (
                &form.host,
                now.host.as_deref().unwrap_or_default().to_owned(),
            ),
            (
                &form.port,
                now.port.map(|port| port.to_string()).unwrap_or_default(),
            ),
            (
                &form.user,
                now.user.as_deref().unwrap_or_default().to_owned(),
            ),
            (
                &form.password,
                now.password.text().unwrap_or_default().to_owned(),
            ),
        ];
        for (field, text) in texts {
            field.update(cx, |field, cx| field.set_value(text, window, cx));
        }
        // The password was saved on another machine or by another user.
        let lost = if now.password.is_unreadable() {
            text::proxy_password_unreadable()
        } else {
            ""
        };
        form.password.update(cx, |password, cx| {
            password.set_placeholder(lost, window, cx);
        });
        form.is_open = now.mode == ProxyMode::Custom;
        form.protocol = now.protocol;
        form.known = now;
        form.bad_host = None;
        form.bad_port = None;
        form.trial = Trial::None;
        form.writing = Task::ready(());
        cx.notify();
    }

    fn typed(&mut self, field: &Entity<InputState>, cx: &mut Context<Self>) {
        if *field == self.proxy.host {
            self.proxy.bad_host = None;
        } else if *field == self.proxy.port {
            self.proxy.bad_port = None;
        }
        self.proxy.trial = Trial::None;
        self.proxy.writing = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TYPED).await;
            let _ = this.update(cx, |this, cx| this.write(cx));
        });
        cx.notify();
    }

    /// Applies the values in the form if they are a valid proxy.
    fn write(&mut self, cx: &mut Context<Self>) {
        let proxy = self.proxy.typed(cx);
        if self.proxy.is_open && is_proxy(&proxy) {
            self.set(proxy, cx);
        }
        cx.notify();
    }

    fn set(&mut self, proxy: Proxy, cx: &mut Context<Self>) {
        self.proxy.known = proxy.clone();
        parts::change(cx, |settings| settings.proxy = proxy);
    }

    fn choose(&mut self, mode: ProxyMode, cx: &mut Context<Self>) {
        self.proxy.is_open = mode == ProxyMode::Custom;
        self.proxy.writing = Task::ready(());
        if self.proxy.is_open {
            self.write(cx);
            reveal("proxy-form", cx);
        } else {
            let proxy = Proxy {
                mode,
                ..self.proxy.known.clone()
            };
            self.set(proxy, cx);
        }
        cx.notify();
    }

    fn choose_protocol(&mut self, protocol: ProxyProtocol, cx: &mut Context<Self>) {
        self.proxy.protocol = protocol;
        self.proxy.trial = Trial::None;
        self.write(cx);
    }

    fn try_it(&mut self, cx: &mut Context<Self>) {
        let proxy = self.proxy.typed(cx);
        let with_port = Proxy {
            port: Some(1),
            ..proxy.clone()
        };
        self.proxy.bad_host = if proxy.host.is_none() {
            Some(text::proxy_host_missing())
        } else if is_proxy(&with_port) {
            None
        } else {
            Some(text::proxy_host_bad())
        };
        self.proxy.bad_port = proxy.port.is_none().then(text::proxy_port_bad);
        self.proxy.trial = match services(cx).engine.try_proxy(&proxy) {
            None => Trial::None,
            Some(answer) => {
                let since = Instant::now();
                let task = cx.spawn(async move |this, cx| {
                    let answer = answer.await;
                    let took = since.elapsed();
                    let _ = this.update(cx, |this, cx| {
                        this.proxy.trial = match answer {
                            Ok(()) => Trial::Works(took),
                            Err(error) => {
                                log::warn!("the proxy does not work: {error}");
                                Trial::Fails(match error.kind {
                                    ErrorKind::Denied => text::proxy_denied(),
                                    ErrorKind::Refused => text::proxy_refused(),
                                    _ => text::proxy_unreachable(),
                                })
                            }
                        };
                        cx.notify();
                    });
                });
                Trial::Running { _task: task }
            }
        };
        cx.notify();
    }
}

impl Form {
    /// The proxy as currently entered in the fields.
    fn typed(&self, cx: &App) -> Proxy {
        let text = |field: &Entity<InputState>| {
            let text = field.read(cx).value();
            let text = text.trim();
            (!text.is_empty()).then(|| text.into())
        };
        let port = text(&self.port).and_then(|port: std::sync::Arc<str>| port.parse().ok());
        let password = self.password.read(cx).value();
        Proxy {
            mode: ProxyMode::Custom,
            protocol: self.protocol,
            host: text(&self.host),
            port: port.filter(|port| *port != 0),
            user: text(&self.user),
            password: if password.is_empty() && self.known.password.is_unreadable() {
                self.known.password.clone()
            } else {
                Secret::new(password.as_ref())
            },
        }
    }

    /// Describes what is used until the form contains a valid proxy.
    fn meanwhile(&self, cx: &App) -> Option<String> {
        if is_proxy(&self.typed(cx)) {
            return None;
        }
        Some(match (self.known.mode, &self.known.host, self.known.port) {
            (ProxyMode::Custom, Some(host), Some(port)) => text::proxy_meanwhile(host, port),
            _ => text::proxy_incomplete().to_owned(),
        })
    }

    fn status(&self, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let said = |icon: Option<(IconName, gpui::Hsla)>, text: SharedString| {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(theme.text_small)
                .text_color(theme.text_secondary)
                .children(icon.map(|(icon, color)| Icon::new(icon).size(px(14.)).color(color)))
                .child(text)
        };
        match &self.trial {
            Trial::None => said(None, self.meanwhile(cx).unwrap_or_default().into())
                .text_color(theme.text_tertiary)
                .into_any_element(),
            Trial::Running { .. } => busy(text::proxy_trying(), cx).flex_1().into_any_element(),
            Trial::Works(took) => said(
                Some((IconName::CircleCheck, theme.success)),
                text::proxy_works(took.as_millis()).into(),
            )
            .into_any_element(),
            Trial::Fails(why) => said(Some((IconName::CircleAlert, theme.danger)), (*why).into())
                .text_color(theme.danger)
                .into_any_element(),
        }
    }
}

/// A text field with its label above it.
fn named(name: &'static str, field: TextField, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .text_size(theme.text_small)
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_secondary)
                .child(name),
        )
        .child(field)
}

fn form(this: &Entity<Content>, cx: &App) -> impl IntoElement + use<> {
    let form = &this.read(cx).proxy;
    let line = || div().flex().items_start().gap(px(12.));
    let protocol = PROTOCOLS.iter().position(|it| it.0 == form.protocol);
    let (choose, attempt) = (this.clone(), this.clone());
    let protocols = Segmented::new("proxy-protocol", protocol.unwrap_or(usize::MAX))
        .snug()
        .items(PROTOCOLS.map(|it| it.1))
        .on_change(move |index, _, cx| {
            choose.update(cx, |this, cx| this.choose_protocol(PROTOCOLS[index].0, cx));
        });
    let host = TextField::new("proxy-host", &form.host).error(form.bad_host);
    let port = TextField::new("proxy-port", &form.port).error(form.bad_port);
    let user = TextField::new("proxy-user", &form.user);
    let password = TextField::new("proxy-password", &form.password);
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(line().child(protocols))
        .child(
            line()
                .child(named(text::proxy_host(), host, cx).flex_1().min_w_0())
                .child(named(text::proxy_port(), port, cx).flex_none().w(px(120.))),
        )
        .child(
            line()
                .child(named(text::proxy_user(), user, cx).flex_1().min_w_0())
                .child(
                    named(text::proxy_password(), password, cx)
                        .flex_1()
                        .min_w_0(),
                ),
        )
        .child(
            line()
                .items_center()
                .min_h(px(28.))
                .child(form.status(cx))
                .child(button("try-proxy", text::proxy_try(), move |_, cx| {
                    attempt.update(cx, |this, cx| this.try_it(cx));
                })),
        )
}

/// The settings that the form changes.
fn details() -> [Rc<dyn Setting>; 5] {
    [
        Rc::new(setting!(proxy.protocol)),
        Rc::new(setting!(proxy.host)),
        Rc::new(setting!(proxy.port)),
        Rc::new(setting!(proxy.user)),
        Rc::new(setting!(proxy.password)),
    ]
}

impl Content {
    fn network(&self, cx: &mut Context<Self>) -> Group {
        let (this, is_open) = (cx.entity(), self.proxy.is_open);
        let mode = if is_open {
            ProxyMode::Custom
        } else {
            self.proxy.known.mode
        };
        let choose = this.clone();
        let modes = Item::row("proxy", text::proxy(), move |_, _| {
            let chosen = MODES.iter().position(|it| it.0 == mode);
            Segmented::new("proxy", chosen.unwrap_or(usize::MAX))
                .snug()
                .items(MODES.map(|it| it.1()))
                .on_change(move |index, _, cx| {
                    choose.update(cx, |this, cx| this.choose(MODES[index].0, cx));
                })
        })
        .words(text::proxy_words())
        .of(setting!(proxy.mode));
        let group = Group::titled(text::network()).item(modes);
        if !is_open {
            return group;
        }
        let mut item = Item::block("proxy-form", text::proxy_form(), move |_, cx| {
            form(&this, cx)
        })
        .words(text::proxy_form_words());
        item.settings.extend(details());
        group.item(item)
    }
}

/// Behavior that differs from the official client.
fn differences() -> Group {
    let compress = Item::switch("compress", text::compress(), setting!(service.compress))
        .hint(text::compress_hint())
        .words(text::compress_words());
    let mainland = Item::switch(
        "from-mainland",
        text::from_mainland(),
        setting!(service.from_mainland),
    )
    .hint(text::from_mainland_hint())
    .words(text::from_mainland_words());
    let pictures = Item::switch(
        "small-pictures",
        text::small_pictures(),
        setting!(service.small_pictures),
    )
    .hint(text::small_pictures_hint())
    .words(text::small_pictures_words());
    let playlists = Item::switch(
        "keep-playlists",
        text::keep_playlists(),
        setting!(service.keep_playlists),
    )
    .hint(text::keep_playlists_hint())
    .words(text::keep_playlists_words());
    let recent = Item::switch(
        "trust-recent",
        text::trust_recent(),
        setting!(service.trust_recent),
    )
    .hint(text::trust_recent_hint())
    .words(text::trust_recent_words());
    Group::titled(text::differences())
        .item(mainland)
        .item(compress)
        .item(pictures)
        .item(playlists)
        .item(recent)
}

impl Shows for Content {
    fn groups(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let now = parts::now(cx).system.clone();
        let autostart = Item::switch("autostart", text::autostart(), setting!(system.autostart))
            .hint(if autostart::is_turned_off(cx) {
                text::autostart_turned_off()
            } else {
                ""
            })
            .words(text::autostart_words());
        let hidden = Item::switch(
            "start-hidden",
            text::start_hidden(),
            setting!(system.start_hidden),
        )
        .words(text::start_hidden_words())
        .dim(!now.autostart);
        let close_button = Item::segments(
            "close-button",
            text::close_button(),
            setting!(system.close_button),
            &[
                (CloseButton::Hide, text::close_button_to_tray()),
                (CloseButton::Quit, common::quit()),
            ],
        )
        .words(text::close_button_words());
        let progress = Item::switch(
            "taskbar-progress",
            text::taskbar_progress(),
            setting!(system.taskbar_progress),
        )
        .hint(text::taskbar_progress_hint())
        .words(text::taskbar_progress_words());

        let web_links = Item::switch("web-links", text::web_links(), setting!(system.web_links))
            .hint(text::web_links_hint())
            .words(text::web_links_words());

        let songs = Item::switch(
            "notify-song",
            text::notify_song(),
            setting!(system.notify_song),
        )
        .hint(text::notify_song_hint())
        .words(text::notify_song_words());
        let downloads = Item::switch(
            "notify-download",
            text::notify_download(),
            setting!(system.notify_download),
        )
        .words(text::notify_download_words());

        let onboarding = Item::row("onboarding", text::onboarding(), |_, _| {
            button("onboarding", text::onboarding_start(), |_, cx| {
                onboarding::open_again(cx)
            })
        })
        .hint(text::onboarding_hint())
        .words(text::onboarding_words());
        let everything = Item::row("reset-all", text::everything(), |_, _| {
            button("reset-all", text::everything_reset(), |_, cx| reset_all(cx))
        })
        .hint(text::everything_hint())
        .words(text::everything_words());
        vec![
            Group::titled(text::start_and_close())
                .item(autostart)
                .item(hidden)
                .item(close_button),
            Group::titled(text::taskbar()).item(progress),
            Group::titled(text::notices()).item(songs).item(downloads),
            Group::titled(text::browser()).item(web_links),
            self.network(cx),
            differences(),
            Group::new().item(onboarding).item(everything),
        ]
    }

    /// The proxy form keeps its values while another mode is selected, so they
    /// are reset together with the mode.
    fn all_groups(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let is_open = self.proxy.is_open;
        let mut groups = self.groups(window, cx);
        let modes = groups.iter_mut().flat_map(|group| &mut group.items);
        if let Some(modes) = modes.into_iter().find(|it| !is_open && it.id == "proxy") {
            modes.settings.extend(details());
        }
        groups
    }

    fn entered(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        autostart::look(cx);
    }
}
