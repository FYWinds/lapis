//! How lapis starts and closes, when it says something, and how it gets to the
//! network.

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

/// Without a key for so long, what was typed counts.
const TYPED: Duration = Duration::from_millis(700);

const MODES: [(ProxyMode, &str); 3] = [
    (ProxyMode::System, "跟随系统"),
    (ProxyMode::None, "不用"),
    (ProxyMode::Custom, "自己填"),
];
const PROTOCOLS: [(ProxyProtocol, &str); 2] = [
    (ProxyProtocol::Http, "HTTP"),
    (ProxyProtocol::Socks5, "SOCKS5"),
];

pub struct Content {
    proxy: Form,
}

/// A proxy as it is typed. It becomes the setting only when it is one: with
/// half of it nothing would get to the network.
struct Form {
    is_open: bool,
    protocol: ProxyProtocol,
    host: Entity<InputState>,
    port: Entity<InputState>,
    user: Entity<InputState>,
    password: Entity<InputState>,
    /// The setting this is about, as far as it is known here.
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
            // It may have been to the task manager.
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

    /// Shows the setting, if it was changed by somebody else.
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
        // It is of another machine, or of somebody else on this one.
        let lost = if now.password.is_unreadable() {
            "以前填的读不出来，要重新填"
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

    /// Goes by what is in the form, if that is a proxy.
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
            Some("填一个地址")
        } else if is_proxy(&with_port) {
            None
        } else {
            Some("只填主机名或 IP，不带 http://")
        };
        self.proxy.bad_port = proxy.port.is_none().then_some("1 到 65535");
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
                                    ErrorKind::Denied => "代理不认这个用户名和密码",
                                    ErrorKind::Refused => "这样的代理用不了",
                                    _ => "连不上，看看地址和端口对不对",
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
    /// What is in the fields now.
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

    /// What is used as long as this is not a proxy yet.
    fn meanwhile(&self, cx: &App) -> Option<String> {
        if is_proxy(&self.typed(cx)) {
            return None;
        }
        Some(match (self.known.mode, &self.known.host, self.known.port) {
            (ProxyMode::Custom, Some(host), Some(port)) => {
                format!("填好之前还在用 {host}:{port}")
            }
            _ => "填好地址和端口后才会用上".to_owned(),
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
            Trial::Running { .. } => busy("正在试", cx).flex_1().into_any_element(),
            Trial::Works(took) => said(
                Some((IconName::CircleCheck, theme.success)),
                format!("能连上，{} 毫秒", took.as_millis()).into(),
            )
            .into_any_element(),
            Trial::Fails(why) => said(Some((IconName::CircleAlert, theme.danger)), (*why).into())
                .text_color(theme.danger)
                .into_any_element(),
        }
    }
}

/// A field with its name above.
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
                .child(named("地址", host, cx).flex_1().min_w_0())
                .child(named("端口", port, cx).flex_none().w(px(120.))),
        )
        .child(
            line()
                .child(named("用户名（可不填）", user, cx).flex_1().min_w_0())
                .child(named("密码（可不填）", password, cx).flex_1().min_w_0()),
        )
        .child(
            line()
                .items_center()
                .min_h(px(28.))
                .child(form.status(cx))
                .child(button("try-proxy", "试一下", move |_, cx| {
                    attempt.update(cx, |this, cx| this.try_it(cx));
                })),
        )
}

/// What is in the form.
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
        let modes = Item::row("proxy", "代理", move |_, _| {
            let chosen = MODES.iter().position(|it| it.0 == mode);
            Segmented::new("proxy", chosen.unwrap_or(usize::MAX))
                .snug()
                .items(MODES.map(|it| it.1))
                .on_change(move |index, _, cx| {
                    choose.update(cx, |this, cx| this.choose(MODES[index].0, cx));
                })
        })
        .words("网络 HTTP SOCKS5 proxy")
        .of(setting!(proxy.mode));
        let group = Group::titled("网络").item(modes);
        if !is_open {
            return group;
        }
        let mut item = Item::block("proxy-form", "代理地址", move |_, cx| form(&this, cx))
            .words("端口 HTTP SOCKS5");
        item.settings.extend(details());
        group.item(item)
    }
}

/// What is done in another way than by the client of the service.
fn differences() -> Group {
    let compress = Item::switch("compress", "压缩服务器的回答", setting!(service.compress))
        .hint("少下载八九成，网慢时差别很大。每个请求会多带一个官方没有的标记")
        .words("流量 省流 弱网 gzip 压缩 请求头");
    let pictures = Item::switch(
        "small-pictures",
        "图片用更小的格式",
        setting!(service.small_pictures),
    )
    .hint("封面要 WebP，大的能小到十分之一")
    .words("流量 省流 弱网 封面 WebP");
    let playlists = Item::switch(
        "keep-playlists",
        "提前存好歌单",
        setting!(service.keep_playlists),
    )
    .hint("启动后在后台存好喜欢的、自己建的和钉在侧栏的歌单，没有网络也能打开")
    .words("缓存 离线 预取 后台");
    let recent = Item::switch(
        "trust-recent",
        "刚取过的不再重取",
        setting!(service.trust_recent),
    )
    .hint("首页一小时内、歌曲信息七天内先用存着的，手动刷新照样重取")
    .words("缓存 刷新 首页");
    Group::titled("和官方客户端不同的做法")
        .item(compress)
        .item(pictures)
        .item(playlists)
        .item(recent)
}

impl Shows for Content {
    fn groups(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let now = parts::now(cx).system.clone();
        let autostart = Item::switch("autostart", "开机时启动", setting!(system.autostart))
            .hint(if autostart::is_turned_off(cx) {
                "在任务管理器里被关掉了，在这里打开就恢复"
            } else {
                ""
            })
            .words("自启动 开机启动");
        let hidden = Item::switch(
            "start-hidden",
            "启动后先待在托盘",
            setting!(system.start_hidden),
        )
        .words("开机 最小化 后台")
        .dim(!now.autostart);
        let close_button = Item::segments(
            "close-button",
            "点关闭按钮时",
            setting!(system.close_button),
            &[(CloseButton::Hide, "缩到托盘"), (CloseButton::Quit, "退出")],
        )
        .words("最小化 后台");

        let songs = Item::switch("notify-song", "换歌时", setting!(system.notify_song))
            .hint("窗口在前面时不弹")
            .words("通知 弹窗 提醒");
        let downloads = Item::switch(
            "notify-download",
            "下载完成时",
            setting!(system.notify_download),
        )
        .words("通知 提醒");

        let onboarding = Item::row("onboarding", "重新走一遍首次启动", |_, _| {
            button("onboarding", "开始", |_, cx| onboarding::open_again(cx))
        })
        .hint("现在的设置会保留，改了哪样才变哪样")
        .words("向导 引导 新手 欢迎");
        let everything = Item::row("reset-all", "所有设置", |_, _| {
            button("reset-all", "全部恢复默认", |_, cx| reset_all(cx))
        })
        .hint("不动账号、签名服务和下载的歌")
        .words("重置 初始化");
        vec![
            Group::titled("启动和关闭")
                .item(autostart)
                .item(hidden)
                .item(close_button),
            Group::titled("通知").item(songs).item(downloads),
            self.network(cx),
            differences(),
            Group::new().item(onboarding).item(everything),
        ]
    }

    /// What was filled in stays while another way is chosen, and is put back
    /// with it.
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
