//! Who is signed in, and where else they are.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, Effect, ElementId, FontWeight, Pixels, SharedString, Subscription,
    Task, WeakEntity, Window, canvas, div, prelude::*, px, with_effect,
};
use lapis_model::{
    Account, Device, DeviceKey, DeviceKind, Devices, Error, ErrorKind, Membership, UserId,
};
use lapis_ui::format::Calendar;
use lapis_ui::{
    ActiveTheme, Badge, Button, ButtonVariant, Icon, IconButton, IconName, Message, Skeleton,
    Toast, motion, tipped, toast,
};

use super::item::{Group, Item};
use super::parts::{busy, button, quiet_button};
use super::{Question, Shows, ask, close, is_open};
use crate::account::{avatar, membership};
use crate::route::Route;
use crate::services::{refresh_account, services};
use crate::{login, navigator, words};

/// How long a device takes to go.
const GOES: Duration = Duration::from_millis(300);
/// How often it is looked whether "3 minutes ago" is still true.
const TICK: Duration = Duration::from_secs(20);

/// The devices, as far as they were asked for.
#[derive(Default)]
struct List {
    known: Option<Devices>,
    at: i64,
    is_asking: bool,
    /// What the last question ended with, if not with a list.
    error: Option<Error>,
}

pub struct Content {
    user: Option<UserId>,
    is_refreshing: bool,
    is_stale: bool,
    list: List,
    asking: Task<()>,
    /// The device that is being signed out.
    removing: Option<DeviceKey>,
    /// It is signed out and leaves the list since then.
    going: Option<(DeviceKey, Instant)>,
    /// Why one could not be signed out.
    refused: Option<(DeviceKey, SharedString)>,
    row: Rc<Cell<Pixels>>,
    ticking: Task<()>,
    _watching: Subscription,
}

impl Content {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let library = services(cx).library.clone();
        let user = library.read(cx).user().map(|account| account.user.id);
        Self {
            user,
            is_refreshing: false,
            is_stale: false,
            list: List::default(),
            asking: Task::ready(()),
            removing: None,
            going: None,
            refused: None,
            row: Rc::default(),
            ticking: Task::ready(()),
            _watching: cx.observe(&library, |this, library, cx| {
                let user = library.read(cx).user().map(|account| account.user.id);
                if this.user != user {
                    this.user = user;
                    this.forget();
                }
                cx.notify();
            }),
        }
    }

    /// Somebody else is signed in.
    fn forget(&mut self) {
        self.is_refreshing = false;
        self.is_stale = false;
        self.list = List::default();
        self.asking = Task::ready(());
        self.removing = None;
        self.going = None;
        self.refused = None;
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let (user, answer) = (self.user, refresh_account(cx));
        self.is_refreshing = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                if this.user == user {
                    this.is_refreshing = false;
                    this.is_stale = answer.is_err();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn ask_for_devices(&mut self, cx: &mut Context<Self>) {
        let answer = services(cx).backend().devices();
        self.list.is_asking = true;
        self.refused = None;
        cx.notify();
        self.asking = cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.list.is_asking = false;
                match answer {
                    Ok(devices) => {
                        this.list.known = Some(devices);
                        this.list.at = now();
                        this.list.error = None;
                    }
                    Err(error) => {
                        log::warn!("the devices of the account cannot be had: {error}");
                        this.list.error = Some(error);
                    }
                }
                cx.notify();
            });
        });
    }

    fn remove(&mut self, device: Device, cx: &mut Context<Self>) {
        let answer = services(cx).backend().remove_device(&device.key);
        let user = self.user;
        self.removing = Some(device.key.clone());
        self.refused = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let left = this.update(cx, |this, cx| {
                if this.user != user {
                    return false;
                }
                this.removing = None;
                cx.notify();
                match &answer {
                    Ok(()) => this.going = Some((device.key.clone(), Instant::now())),
                    Err(error) => {
                        log::warn!("a device is still signed in: {error}");
                        this.refused = Some((device.key.clone(), refusal(error)));
                    }
                }
                answer.is_ok()
            });
            if !left.unwrap_or(false) {
                return;
            }
            let goes = if cx.update(|cx| cx.reduce_motion()) {
                Duration::ZERO
            } else {
                motion::paced(GOES)
            };
            cx.background_executor().timer(goes).await;
            let _ = this.update(cx, |this, cx| {
                this.going = None;
                if let Some(devices) = &mut this.list.known {
                    devices.list.retain(|it| it.key != device.key);
                    this.list.at = now();
                }
                let gone = Toast::new(format!("「{}」已经退出登录", name(&device)));
                toast(cx, gone);
                cx.notify();
            });
        })
        .detach();
    }

    fn me(&self, account: &Account, cx: &mut Context<Self>) -> Item {
        let seen = services(cx).library.read(cx).seen_at();
        let seen = seen.map(|at| Calendar::now().ago(at));
        let (is_refreshing, is_stale) = (self.is_refreshing, self.is_stale);
        let said = match (is_refreshing, is_stale, seen) {
            (true, ..) => "正在更新".to_owned(),
            (false, true, Some(seen)) => format!("没更新成功，上次是{seen}"),
            (false, true, None) => "没更新成功".to_owned(),
            (false, false, Some(seen)) => format!("{seen}更新"),
            (false, false, None) => "还没有更新过".to_owned(),
        };
        let said = match account.membership {
            Membership::None => format!("没有开会员　{said}"),
            _ => said,
        };
        let (account, this) = (account.clone(), cx.weak_entity());
        Item::block("account", "账号", move |window, cx| {
            let user = account.user;
            let picture = avatar(&user, 52., window, cx);
            let theme = cx.theme();
            let me = user.id;
            let again = IconButton::new("account-refresh", IconName::RefreshCw)
                .size(px(26.))
                .icon_size(px(13.))
                .tooltip("刷新")
                .disabled(is_refreshing)
                .on_click(move |_, _, cx| {
                    let _ = this.update(cx, |this, cx| this.refresh(cx));
                });
            div()
                .flex()
                .items_center()
                .gap(px(14.))
                .child(picture)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .text_size(theme.text_emphasis)
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .child(SharedString::from(user.name)),
                                )
                                .children(membership(account.membership)),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(2.))
                                .text_size(theme.text_small)
                                .text_color(theme.text_tertiary)
                                .child(said)
                                .child(again),
                        ),
                )
                .child(button("my-page", "我的主页", move |_, cx| {
                    close(cx);
                    navigator::go(Route::Person(me), cx);
                }))
                .child(button("sign-out", "退出登录", |_, cx| login::leave(cx)))
        })
        .words("登录 退出 会员 切换")
    }

    fn devices(&self, cx: &mut Context<Self>) -> Group {
        let list = &self.list;
        let this = cx.weak_entity();
        let load = {
            let this = this.clone();
            move |_: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |this, cx| this.ask_for_devices(cx));
            }
        };
        let group = Group::titled("登录的设备");
        let words = "踢下线 移除 手机 电脑";
        let Some(known) = &list.known else {
            let (is_asking, error) = (list.is_asking, list.error.clone());
            let item = Item::block("devices", "登录的设备", move |_, cx| {
                match error.filter(|_| !is_asking) {
                    Some(error) => failure(&error, load).into_any_element(),
                    None if is_asking => waiting(cx),
                    None => offer(load, cx),
                }
            });
            return group.item(item.flush().words(words));
        };
        let tools = if list.is_asking {
            busy("正在更新", cx).into_any_element()
        } else {
            let theme = cx.theme();
            let (said, color, label) = if list.error.is_some() {
                ("没更新成功".to_owned(), theme.danger, "重试")
            } else {
                let ago = Calendar::now().ago(list.at);
                (format!("{ago}更新"), theme.text_tertiary, "刷新")
            };
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(theme.text_small)
                        .text_color(color)
                        .child(said),
                )
                .child(quiet_button(
                    "devices-refresh",
                    label,
                    IconName::RefreshCw,
                    load,
                ))
                .into_any_element()
        };
        let count = known.list.len();
        let note = format!("{count} 台，最多 {} 台", known.limit);
        let is_full = count >= known.limit as usize;
        let rows: Vec<_> = known
            .list
            .iter()
            .map(|device| {
                let is = |key: &DeviceKey| *key == device.key;
                Row {
                    device: device.clone(),
                    is_removing: self.removing.as_ref().is_some_and(is),
                    is_locked: self.removing.is_some() || self.going.is_some(),
                    going: self.going.as_ref().filter(|it| is(&it.0)).map(|it| it.1),
                    refused: self
                        .refused
                        .as_ref()
                        .filter(|it| is(&it.0))
                        .map(|it| it.1.clone()),
                }
            })
            .collect();
        let height = self.row.clone();
        let item = Item::block("devices", "登录的设备", move |window, cx| {
            let rows: Vec<_> = rows
                .into_iter()
                .enumerate()
                .map(|(index, row)| row.draw(index, &height, &this, window, cx))
                .collect();
            let theme = cx.theme();
            div().children(rows).when(is_full, |list| {
                let sign = Icon::new(IconName::Info).size(px(14.));
                list.child(
                    div()
                        .px(px(16.))
                        .py(px(11.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .border_t_1()
                        .border_color(theme.divider)
                        .text_size(theme.text_small)
                        .text_color(theme.text_secondary)
                        .child(sign)
                        .child("已经满了，再登录一台会自动移除最久没用的那台"),
                )
            })
        });
        group
            .note(note)
            .tools(tools)
            .item(item.flush().words(words))
    }
}

fn now() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

fn name(device: &Device) -> SharedString {
    if device.name.trim().is_empty() {
        "没有名字的设备".into()
    } else {
        device.name.clone().into()
    }
}

fn refusal(error: &Error) -> SharedString {
    if error.kind == ErrorKind::Verification {
        return "移除它要短信验证，这里做不了，请在手机上的网易云音乐里移除".into();
    }
    format!("没能移除：{}", words::trouble(error)).into()
}

/// Before anybody has asked.
fn offer(load: impl Fn(&mut Window, &mut App) + 'static, cx: &App) -> AnyElement {
    let theme = cx.theme();
    div()
        .min_h(px(56.))
        .px(px(16.))
        .py(px(10.))
        .flex()
        .items_center()
        .gap(px(16.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(theme.text_small)
                .text_color(theme.text_secondary)
                .child("这个账号在哪些电脑和手机上登录着，不用的可以移除"),
        )
        .child(button("devices-load", "查看登录的设备", load))
        .into_any_element()
}

fn failure(error: &Error, load: impl Fn(&mut Window, &mut App) + 'static) -> Message {
    let (icon, title) = match error.kind {
        ErrorKind::Offline => (IconName::WifiOff, "没有网络"),
        _ => (IconName::CircleAlert, "没能加载出来"),
    };
    let message = Message::new(icon, title).action(
        Button::new("devices-again", "重试")
            .icon(IconName::RotateCw)
            .on_click(move |_, window, cx| load(window, cx)),
    );
    match &error.notice {
        Some(notice) => message.text(notice.clone()),
        None => message,
    }
}

/// The line between two devices.
fn line(cx: &App) -> gpui::Div {
    div()
        .absolute()
        .left(px(50.))
        .right(px(16.))
        .top_0()
        .h(px(1.))
        .bg(cx.theme().divider)
}

fn waiting(cx: &App) -> AnyElement {
    let theme = cx.theme();
    let rows = (0..3).map(|index| {
        // As high as the line of text it stands for.
        let text = |width: f32, size: Pixels| {
            let bar = Skeleton::new().w(px(width)).h(px(10.)).rounded(px(4.));
            div()
                .relative()
                .text_size(size)
                .child("\u{3000}")
                .child(div().absolute().inset_0().flex().items_center().child(bar))
        };
        div()
            .relative()
            .min_h(px(56.))
            .px(px(16.))
            .py(px(8.))
            .flex()
            .items_center()
            .gap(px(14.))
            .when(index > 0, |row| row.child(line(cx)))
            .child(Skeleton::new().size(px(20.)).rounded(px(4.)))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(text(130. - 18. * index as f32, theme.text_body))
                    .child(text(170., theme.text_small)),
            )
    });
    div().children(rows).into_any_element()
}

struct Row {
    device: Device,
    is_removing: bool,
    /// One after the other.
    is_locked: bool,
    going: Option<Instant>,
    refused: Option<SharedString>,
}

impl Row {
    fn about(&self) -> String {
        let device = &self.device;
        let when = if device.current {
            Some("正在使用".to_owned())
        } else {
            (device.last_active > 0).then(|| Calendar::now().ago(device.last_active))
        };
        let known = |text: &Option<std::sync::Arc<str>>| {
            let text = text.as_deref().map(str::trim);
            text.filter(|text| !text.is_empty() && *text != "未知")
                .map(str::to_owned)
        };
        let parts = [known(&device.place), when, known(&device.signed_in_by)];
        parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
    }

    fn draw(
        self,
        index: usize,
        height: &Rc<Cell<Pixels>>,
        this: &WeakEntity<Content>,
        window: &mut Window,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme();
        let icon = match self.device.kind {
            DeviceKind::Phone => IconName::Smartphone,
            DeviceKind::Tablet => IconName::Tablet,
            DeviceKind::Computer | DeviceKind::Car | DeviceKind::Other => IconName::Monitor,
        };
        let name = name(&self.device);
        let about = match &self.refused {
            Some(why) => div().text_color(theme.danger).child(why.clone()),
            None => div().text_color(theme.text_tertiary).child(self.about()),
        };
        let key = SharedString::from(self.device.key.0.clone());
        let end = if self.device.current {
            Badge::new("这台").into_any_element()
        } else if self.is_removing {
            busy("正在移除", cx).into_any_element()
        } else {
            let (device, this) = (self.device.clone(), this.clone());
            Button::new(ElementId::Name(format!("remove-{key}").into()), "移除")
                .small()
                .disabled(self.is_locked)
                .on_click(move |_, _, cx| confirm(&device, &this, cx))
                .into_any_element()
        };
        let measured = height.clone();
        let row = div()
            .relative()
            .min_h(px(56.))
            .px(px(16.))
            .py(px(8.))
            .flex()
            .items_center()
            .gap(px(14.))
            .when(index > 0, |row| row.child(line(cx)))
            .child(Icon::new(icon).size(px(20.)).color(theme.text_secondary))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(tipped(
                        ElementId::Name(format!("device-{key}").into()),
                        name.clone(),
                        div().truncate().font_weight(FontWeight::MEDIUM).child(name),
                    ))
                    .child(about.text_size(theme.text_small)),
            )
            .child(end);
        let Some(since) = self.going else {
            let measure = canvas(
                move |bounds, _, _| measured.set(bounds.size.height),
                |_, _, _, _| {},
            );
            return row
                .child(measure.absolute().size_full().left_0().top_0())
                .into_any_element();
        };
        // It fades first, then the ones below close the gap.
        const FADES: f32 = 0.4;
        let gone = motion::since(since, GOES, motion::EMPHASIZED_OUT, window, cx);
        let shut = ((gone - FADES) / (1. - FADES)).max(0.);
        let row = with_effect(row, Effect::new().opacity(1. - (gone / FADES).min(1.)));
        div()
            .h(height.get() * (1. - shut))
            .overflow_hidden()
            .child(row)
            .into_any_element()
    }
}

fn confirm(device: &Device, this: &WeakEntity<Content>, cx: &mut App) {
    let (this, device) = (this.clone(), device.clone());
    let question = Question {
        title: format!("移除「{}」？", name(&device)).into(),
        text: "它会退出登录，要用时得重新登录。".into(),
        yes: "移除".into(),
        is_danger: true,
        then: Rc::new(move |_, cx| {
            let device = device.clone();
            let _ = this.update(cx, |this, cx| this.remove(device, cx));
        }),
    };
    ask(question, cx);
}

impl Shows for Content {
    fn entered(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        // What it says about times goes on being true.
        self.ticking = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let is_seen = this.update(cx, |_, cx| {
                    cx.notify();
                    is_open(cx)
                });
                if !is_seen.unwrap_or(false) {
                    return;
                }
            }
        });
    }

    fn groups(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let account = services(cx).library.read(cx).user().cloned();
        let Some(account) = account else {
            let sign_in = Item::block("account", "账号", |_, _| {
                Message::new(IconName::CircleUser, "登录后才能看到")
                    .text("登录后能查看和移除登录的设备")
                    .action(
                        Button::new("settings-sign-in", "登录")
                            .variant(ButtonVariant::Primary)
                            .on_click(|_, _, cx| login::open(cx)),
                    )
            });
            return vec![Group::new().item(sign_in.words("登录 退出 会员 设备"))];
        };
        vec![Group::new().item(self.me(&account, cx)), self.devices(cx)]
    }
}
