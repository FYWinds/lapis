//! The signed-in account and the devices it is signed in on, followed by the
//! privacy settings.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, Effect, ElementId, Entity, FontWeight, Pixels, SharedString,
    Subscription, Task, WeakEntity, Window, canvas, div, prelude::*, px, with_effect,
};
use lapis_model::{
    Account, Device, DeviceKey, DeviceKind, Devices, Error, ErrorKind, Load, Membership, UserId,
};
use lapis_ui::format::Calendar;
use lapis_ui::{
    ActiveTheme, Badge, Button, ButtonVariant, Icon, IconButton, IconName, Message, Skeleton,
    Toast, motion, tipped, toast,
};

use super::item::{Group, Item};
use super::parts::{busy, button, quiet_button};
use super::{AnySection as _, Shows, close, is_open, privacy};
use crate::app::session;
use crate::data::days;
use crate::dialogs::{Question, ask};
use crate::services::services;
use crate::shell::account::{avatar, membership};
use crate::shell::navigator;
use crate::shell::route::Route;
use crate::text::{common, settings_account as text};
use crate::{login, words};

/// Duration of the animation that removes a device from the list.
const GOES: Duration = Duration::from_millis(300);
/// How often relative times such as "3 minutes ago" are refreshed.
const TICK: Duration = Duration::from_secs(20);

pub struct Content {
    user: Option<UserId>,
    is_refreshing: bool,
    is_stale: bool,
    devices: Load<Devices>,
    /// When the displayed device list was last up to date.
    known_at: i64,
    asking: Task<()>,
    /// The device being signed out.
    removing: Option<DeviceKey>,
    /// The signed-out device that is leaving the list, and since when.
    going: Option<(DeviceKey, Instant)>,
    /// The device that could not be signed out, and why.
    refused: Option<(DeviceKey, SharedString)>,
    row: Rc<Cell<Pixels>>,
    ticking: Task<()>,
    privacy: Entity<privacy::Content>,
    _watching: [Subscription; 2],
}

impl Content {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let library = services(cx).library.clone();
        let user = library.read(cx).user_id();
        let privacy = cx.new(|cx| privacy::Content::new(window, cx));
        Self {
            user,
            is_refreshing: false,
            is_stale: false,
            devices: Load::default(),
            known_at: 0,
            asking: Task::ready(()),
            removing: None,
            going: None,
            refused: None,
            row: Rc::default(),
            ticking: Task::ready(()),
            _watching: [
                cx.observe(&library, |this, library, cx| {
                    let user = library.read(cx).user_id();
                    if this.user != user {
                        this.user = user;
                        this.forget();
                    }
                    cx.notify();
                }),
                cx.observe(&privacy, |_, _, cx| cx.notify()),
            ],
            privacy,
        }
    }

    /// Resets the state when the signed-in user changes.
    fn forget(&mut self) {
        self.is_refreshing = false;
        self.is_stale = false;
        self.devices.clear();
        self.asking = Task::ready(());
        self.removing = None;
        self.going = None;
        self.refused = None;
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let (user, answer) = (self.user, session::refresh(cx));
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
        let answer = services(cx).ask(|it| it.devices());
        self.devices.begin();
        self.refused = None;
        cx.notify();
        self.asking = cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                match &answer {
                    Ok(_) => this.known_at = days::stamp(),
                    Err(error) => log::warn!("cannot load the devices of the account: {error}"),
                }
                this.devices.finish(answer);
                cx.notify();
            });
        });
    }

    fn remove(&mut self, device: Device, cx: &mut Context<Self>) {
        let answer = services(cx).ask(|it| it.remove_device(&device.key));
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
                        log::warn!("cannot sign out a device: {error}");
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
                if let Some(devices) = this.devices.value_mut() {
                    devices.list.retain(|it| it.key != device.key);
                    this.known_at = days::stamp();
                }
                let gone = Toast::new(text::device_removed(name(&device)));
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
            (true, ..) => text::updating().to_owned(),
            (false, true, Some(seen)) => text::not_updated_since(seen),
            (false, true, None) => text::not_updated().to_owned(),
            (false, false, Some(seen)) => text::updated(seen),
            (false, false, None) => text::never_updated().to_owned(),
        };
        let said = match account.membership {
            Membership::None => format!("{}　{said}", text::no_membership()),
            _ => said,
        };
        let (account, this) = (account.clone(), cx.weak_entity());
        Item::block("account", text::me(), move |window, cx| {
            let user = account.user;
            let picture = avatar(&user, 52., window, cx);
            let theme = cx.theme();
            let me = user.id;
            let again = IconButton::new("account-refresh", IconName::RefreshCw)
                .size(px(26.))
                .icon_size(px(13.))
                .tooltip(text::refresh())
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
                .child(button("my-page", common::my_page(), move |_, cx| {
                    close(cx);
                    navigator::go(Route::Person(me), cx);
                }))
                .child(button("sign-out", common::sign_out(), |_, cx| {
                    login::leave(cx)
                }))
        })
        .words(text::me_words())
    }

    fn devices(&self, cx: &mut Context<Self>) -> Group {
        let this = cx.weak_entity();
        let load = {
            let this = this.clone();
            move |_: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |this, cx| this.ask_for_devices(cx));
            }
        };
        let group = Group::titled(text::devices());
        let words = text::devices_words();
        let is_asking = self.devices.is_loading();
        let Some(known) = self.devices.value() else {
            let error = self.devices.error().cloned();
            let item = Item::block("devices", text::devices(), move |_, cx| match error {
                Some(error) => failure(&error, load).into_any_element(),
                None if is_asking => waiting(cx),
                None => offer(load, cx),
            });
            return group.item(item.flush().words(words));
        };
        let tools = if is_asking {
            busy(text::updating(), cx).into_any_element()
        } else {
            let theme = cx.theme();
            let (said, color, label) = if self.devices.error().is_some() {
                (
                    text::not_updated().to_owned(),
                    theme.danger,
                    common::retry(),
                )
            } else {
                let ago = Calendar::now().ago(self.known_at);
                (text::updated(ago), theme.text_tertiary, text::refresh())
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
        let note = text::devices_count(count, known.limit);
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
        let item = Item::block("devices", text::devices(), move |window, cx| {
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
                        .child(text::devices_full()),
                )
            })
        });
        group
            .note(note)
            .tools(tools)
            .item(item.flush().words(words))
    }
}

fn name(device: &Device) -> SharedString {
    if device.name.trim().is_empty() {
        text::unnamed_device().into()
    } else {
        device.name.clone().into()
    }
}

fn refusal(error: &Error) -> SharedString {
    if error.kind == ErrorKind::Verification {
        return text::remove_by_phone().into();
    }
    text::not_removed(words::trouble(error)).into()
}

/// Shown until the devices are requested for the first time.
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
                .child(text::devices_about()),
        )
        .child(button("devices-load", text::devices_see(), load))
        .into_any_element()
}

fn failure(error: &Error, load: impl Fn(&mut Window, &mut App) + 'static) -> Message {
    let (icon, title) = match error.kind {
        ErrorKind::Offline => (IconName::WifiOff, common::no_network()),
        _ => (IconName::CircleAlert, common::not_loaded()),
    };
    let message = Message::new(icon, title).action(
        Button::new("devices-again", common::retry())
            .icon(IconName::RotateCw)
            .on_click(move |_, window, cx| load(window, cx)),
    );
    match &error.notice {
        Some(notice) => message.text(notice.clone()),
        None => message,
    }
}

/// The divider between two devices.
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
        // As tall as the line of text it replaces.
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
    /// Devices are signed out one at a time.
    is_locked: bool,
    going: Option<Instant>,
    refused: Option<SharedString>,
}

impl Row {
    fn about(&self) -> String {
        let device = &self.device;
        let when = if device.current {
            Some(text::in_use().to_owned())
        } else {
            device.last_active.map(|at| Calendar::now().ago(at))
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
            Badge::new(text::this_device()).into_any_element()
        } else if self.is_removing {
            busy(text::removing(), cx).into_any_element()
        } else {
            let (device, this) = (self.device.clone(), this.clone());
            Button::new(
                ElementId::Name(format!("remove-{key}").into()),
                common::remove(),
            )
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
        // The row fades out first, then the rows below close the gap.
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
        title: text::remove_ask(name(&device)).into(),
        text: text::remove_ask_text().into(),
        yes: common::remove().into(),
        is_danger: true,
        then: Rc::new(move |cx| {
            let device = device.clone();
            let _ = this.update(cx, |this, cx| this.remove(device, cx));
        }),
    };
    ask(question, cx);
}

impl Shows for Content {
    fn entered(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        // Keeps the relative times current while the settings are open.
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

    fn groups(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let account = services(cx).library.read(cx).user().cloned();
        let mut groups = match account {
            Some(account) => vec![Group::new().item(self.me(&account, cx)), self.devices(cx)],
            None => {
                let sign_in = Item::block("account", text::me(), |_, _| {
                    Message::new(IconName::CircleUser, text::sign_in_first())
                        .text(text::sign_in_first_hint())
                        .action(
                            Button::new("settings-sign-in", common::sign_in())
                                .variant(ButtonVariant::Primary)
                                .on_click(|_, _, cx| login::open(cx)),
                        )
                });
                vec![Group::new().item(sign_in.words(text::me_words_signed_out()))]
            }
        };
        groups.extend(self.privacy.groups(window, cx));
        groups
    }
}
