//! Signing in: a code to scan with the phone, everything that can come of it,
//! and the question before signing out.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AsyncApp, ClickEvent, Context, Div, Effect, ElementId, FontWeight, Global,
    IntoElement, Render, SharedString, Task, WeakEntity, Window, div, point, prelude::*, px, rgb,
    transparent_black, white, with_effect,
};
use gpui_base::transition;
use lapis_model::{Account, Error, ErrorKind, LoginStep, SessionEnd, SessionEndCause, UserRef};
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, ComponentMeta, ComponentUse, ConfirmDialog, Icon,
    IconButton, IconName, Overlay, Spinner, Toast, component_meta, focus, focus_ring, motion,
    toast,
};

use crate::account::avatar;
use crate::engine::Change;
use crate::qr_code::QrCode;
use crate::services::{change_account, services};

static META: ComponentMeta = component_meta!("Login");

const SIZE: (f32, f32) = (400., 470.);
/// The square with the code.
const CARD: f32 = 208.;
/// Room for three lines, whatever is said, so that the square never moves.
const SAYING: f32 = 78.;
const PICTURE: f32 = 92.;
/// How long it can be seen that it worked.
const DONE: Duration = Duration::from_millis(1_300);
/// How fast what is on the square changes.
const CHANGE: Duration = Duration::from_millis(300);

struct Installed(WeakEntity<LoginLayer>);

impl Global for Installed {}

/// Opens the way to sign in. Nothing happens if it is open.
pub fn open(cx: &mut App) {
    with_layer(cx, |this, cx| this.open(None, cx));
}

/// Tells whoever was signed in that they no longer are, and how to come back.
pub fn session_ended(end: SessionEnd, who: Option<Account>, cx: &mut App) {
    with_layer(cx, |this, cx| {
        this.leaving = false;
        this.open(Some(Ended::new(end, who)), cx);
    });
}

/// Asks whether to sign out, and does it.
pub fn leave(cx: &mut App) {
    with_layer(cx, |this, cx| {
        this.leaving = true;
        cx.notify();
    });
}

fn with_layer(cx: &mut App, then: impl FnOnce(&mut LoginLayer, &mut Context<LoginLayer>)) {
    let layer = cx.try_global::<Installed>().map(|it| it.0.clone());
    if let Some(layer) = layer {
        let _ = layer.update(cx, then);
    }
}

/// What is said instead of only "sign in" when the session has ended.
#[derive(Debug, PartialEq, Eq)]
struct Ended {
    title: SharedString,
    /// The name may be cut short, the rest may not.
    name: Option<SharedString>,
    text: SharedString,
}

impl Ended {
    fn new(end: SessionEnd, who: Option<Account>) -> Self {
        let name = who.map(|account| SharedString::from(account.user.name));
        let (name, text) = match (end.message, end.cause, name) {
            (Some(message), ..) => (None, message.into()),
            (None, SessionEndCause::OtherDevice, _) => {
                (None, "这台电脑的设备标识变了，要重新扫一次码".into())
            }
            (None, _, Some(name)) => (Some(name), "，重新扫一次码就能接着用".into()),
            (None, _, None) => (None, "重新扫一次码就能接着用".into()),
        };
        Self {
            title: end.title.map_or("登录失效了".into(), Into::into),
            name,
            text,
        }
    }
}

/// How far it has come.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Stage {
    /// Getting a code.
    Asking,
    /// The code can be scanned.
    Waiting,
    /// Somebody did, and has to agree on their phone.
    Scanned(UserRef),
    /// The code no longer works. The service does not say whether it was too
    /// old or whether they did not agree; it can be told by what came before.
    Over {
        scanned: bool,
    },
    Offline,
    /// Something else went wrong, and this is what to say about it.
    Failed(SharedString),
    Done(UserRef),
}

impl Stage {
    fn failed(error: &Error) -> Self {
        match (error.kind, &error.notice) {
            (ErrorKind::Offline, _) => Self::Offline,
            // The puzzle the service wants solved is its own, on a page of its
            // own, and only its own clients can show that.
            (ErrorKind::Verification, _) => {
                Self::Failed("这次登录要先过安全验证，\n先在官方客户端登录一次再来".into())
            }
            (_, Some(notice)) => Self::Failed(notice.clone().into()),
            _ => Self::Failed("网易云没有正常回应，过一会儿再试".into()),
        }
    }

    #[cfg(feature = "devtools")]
    fn name(&self) -> &'static str {
        match self {
            Self::Asking => "asking",
            Self::Waiting => "waiting",
            Self::Scanned(_) => "scanned",
            Self::Over { scanned: false } => "expired",
            Self::Over { scanned: true } => "declined",
            Self::Offline => "offline",
            Self::Failed(_) => "failed",
            Self::Done(_) => "done",
        }
    }
}

/// Lies over the shell, and shows nothing most of the time.
pub struct LoginLayer {
    open: bool,
    ended: Option<Ended>,
    stage: Stage,
    /// When the stage changed. The one it opens with does not move in.
    since: Option<Instant>,
    /// The latest code; it stays for as long as it takes to fade away.
    code: Option<Rc<QrCode>>,
    /// Follows the code. The service is no longer asked once it is dropped.
    following: Task<()>,
    leaving: bool,
    /// Counts how often it was opened: what changes on the square does not go on
    /// from where it was the last time.
    times: usize,
}

impl LoginLayer {
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.set_global(Installed(cx.weak_entity()));
        Self {
            open: false,
            ended: None,
            stage: Stage::Asking,
            since: None,
            code: None,
            following: Task::ready(()),
            leaving: false,
            times: 0,
        }
    }

    fn open(&mut self, ended: Option<Ended>, cx: &mut Context<Self>) {
        if self.open && ended.is_none() {
            return;
        }
        let was_open = std::mem::replace(&mut self.open, true);
        self.ended = ended;
        if !was_open {
            self.code = None;
            self.times += 1;
            self.ask(cx);
            self.since = None;
        }
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if !std::mem::replace(&mut self.open, false) {
            return;
        }
        self.following = Task::ready(());
        if let Stage::Done(_) = self.stage {
            toast(cx, Toast::new("已登录").icon(IconName::Check));
        }
        cx.notify();
    }

    fn show(&mut self, stage: Stage, cx: &mut Context<Self>) {
        if self.stage != stage {
            self.stage = stage;
            self.since = Some(Instant::now());
            cx.notify();
        }
    }

    /// Gets a new code and follows that one.
    fn ask(&mut self, cx: &mut Context<Self>) {
        self.show(Stage::Asking, cx);
        self.following = cx.spawn(async move |this, cx| {
            if let Err(error) = Self::follow(&this, cx).await {
                log::warn!("signing in: {error}");
                let _ = this.update(cx, |this, cx| this.show(Stage::failed(&error), cx));
            }
        });
    }

    /// Returns when it is decided, one way or the other.
    async fn follow(this: &WeakEntity<Self>, cx: &mut AsyncApp) -> Result<(), Error> {
        let code = cx.update(|cx| services(cx).backend().login_code()).await?;
        let content = code.content.clone();
        let drawn = cx.background_spawn(async move { QrCode::new(&content) });
        let drawn = drawn
            .await
            .ok_or_else(|| Error::new(ErrorKind::Protocol, "the code is too long to be drawn"))?;
        let _ = this.update(cx, |this, cx| {
            this.code = Some(Rc::new(drawn));
            this.show(Stage::Waiting, cx);
        });
        let mut scanned = false;
        loop {
            let step = cx.update(|cx| services(cx).backend().login_step(&code));
            let stage = match step.await? {
                LoginStep::Waiting => continue,
                LoginStep::Scanned { name, avatar } => {
                    scanned = true;
                    Stage::Scanned(UserRef {
                        // Not told yet; it only colours a missing picture.
                        id: lapis_model::UserId(0),
                        name,
                        avatar,
                    })
                }
                LoginStep::Expired => Stage::Over { scanned },
                LoginStep::Done(account) => {
                    let user = account.user.clone();
                    let _ = this.update(cx, |this, cx| {
                        // Everything behind this fills while one reads it.
                        change_account(Change::SignedIn(account), cx);
                        this.show(Stage::Done(user), cx);
                    });
                    cx.background_executor().timer(DONE).await;
                    let _ = this.update(cx, |this, cx| this.close(cx));
                    return Ok(());
                }
            };
            let is_over = matches!(stage, Stage::Over { .. });
            let _ = this.update(cx, |this, cx| this.show(stage, cx));
            if is_over {
                return Ok(());
            }
        }
    }

    /// A button that starts again with a new code.
    fn again(label: &'static str, cx: &mut Context<Self>) -> Button {
        Button::new("login-again", label)
            .icon(IconName::RotateCw)
            .variant(ButtonVariant::Primary)
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.ask(cx)))
    }

    /// What is on the square, above the code.
    fn sign(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme();
        let (tertiary, spinning) = (theme.text_tertiary, theme.text_secondary);
        let (good, around) = (theme.success, theme.raised);
        let trouble = |icon, cx: &mut Context<Self>| {
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(16.))
                .child(Icon::new(icon).size(px(34.)).color(tertiary))
                .child(Self::again("重试", cx))
                .into_any_element()
        };
        Some(match &self.stage {
            Stage::Waiting => return None,
            Stage::Asking => Spinner::new(px(22.), spinning).into_any_element(),
            Stage::Scanned(user) => avatar(user, PICTURE, window, cx).into_any_element(),
            Stage::Over { scanned: false } => Self::again("换一张", cx).into_any_element(),
            Stage::Over { scanned: true } => Self::again("重新扫码", cx).into_any_element(),
            Stage::Offline => trouble(IconName::WifiOff, cx),
            Stage::Failed(_) => trouble(IconName::CircleAlert, cx),
            Stage::Done(user) => div()
                .relative()
                .child(avatar(user, PICTURE, window, cx))
                .child(
                    // The line around it is the panel's own colour.
                    div()
                        .absolute()
                        .right(px(-6.))
                        .bottom(px(-6.))
                        .size(px(38.))
                        .rounded_full()
                        .bg(around)
                        .p(px(4.))
                        .child(
                            div()
                                .size_full()
                                .rounded_full()
                                .bg(good)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(Icon::new(IconName::Check).size(px(17.)).color(white())),
                        ),
                )
                .into_any_element(),
        })
    }

    /// How far what is new on the square, and what is said, has come in.
    fn arrival(&self, length: Duration, window: &mut Window, cx: &App) -> f32 {
        self.since.map_or(1., |since| {
            motion::since(since, length, motion::EMPHASIZED_OUT, window, cx)
        })
    }

    fn card(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let (plain, radius) = (theme.ink(0.05), theme.radius_xl);
        let (seen, blurred) = match self.stage {
            Stage::Waiting => (1., 0.),
            Stage::Over { .. } => (0.12, 1.),
            _ => (0., 0.),
        };
        let times = self.times;
        let mut ease = |name: &'static str, to: f32, window: &mut Window| {
            transition(
                ElementId::from((name, times)),
                to,
                motion::enter(),
                window,
                cx,
            )
        };
        let opacity = ease("login-code", seen, window);
        let blur = ease("login-blur", blurred, window);
        let paper = transition(
            ElementId::from(("login-card", times)),
            if seen > 0. { white() } else { plain },
            motion::enter(),
            window,
            cx,
        );
        let code = self.code.clone().filter(|_| opacity > 0.).map(|code| {
            with_effect(
                div()
                    .absolute()
                    .inset_0()
                    .p(px(18.))
                    // Dark on light in both appearances: a camera wants it so.
                    .child(code.draw(rgb(0x15151a).into())),
                Effect::new().opacity(opacity).blur(px(3.) * blur),
            )
        });
        let arrived = self.arrival(CHANGE, window, cx);
        let sign = self.sign(window, cx).map(|sign| {
            with_effect(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(sign),
                Effect::new().opacity(arrived).scale(0.94 + 0.06 * arrived),
            )
        });
        div()
            .relative()
            .flex_none()
            .size(px(CARD))
            .rounded(radius)
            .bg(paper)
            .border_1()
            .border_color(if seen > 0. {
                gpui::black().opacity(0.06)
            } else {
                transparent_black()
            })
            .children(code)
            .children(sign)
    }

    /// The lines under the square.
    fn saying(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let arrived = self.arrival(Duration::from_millis(360), window, cx);
        let link = matches!(self.stage, Stage::Scanned(_)).then(|| self.other_account(window, cx));
        let title = |name: Option<&UserRef>, rest: SharedString| {
            let name = name.map(|user| {
                let name = SharedString::from(user.name.clone());
                div().min_w_0().truncate().child(name)
            });
            let rest = (!rest.is_empty()).then(|| div().flex_none().child(rest));
            div().max_w_full().flex().children(name).children(rest)
        };
        let (title, text): (Div, SharedString) = match &self.stage {
            Stage::Asking => (title(None, "正在取二维码".into()), "".into()),
            Stage::Waiting => (
                title(None, "用网易云音乐 App 扫一扫".into()),
                "扫完在手机上点确认".into(),
            ),
            Stage::Scanned(user) => (
                title(Some(user), "".into()),
                "在手机上点确认就登录了".into(),
            ),
            Stage::Over { scanned: false } => (title(None, "二维码过期了".into()), "".into()),
            Stage::Over { scanned: true } => (
                title(None, "这次没有登录".into()),
                "手机上取消了，或者等得太久".into(),
            ),
            Stage::Offline => (
                title(None, "没有连上网易云".into()),
                "看看网络，再试一次".into(),
            ),
            Stage::Failed(text) => (title(None, "暂时登录不了".into()), text.clone()),
            Stage::Done(user) => (title(Some(user), "，登录好了".into()), "".into()),
        };
        let theme = cx.theme();
        let words = div()
            .w(px(320.))
            .h(px(SAYING))
            .pt(px(14.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(2.))
            .text_center()
            .child(
                title
                    .flex_none()
                    .line_height(px(21.))
                    .text_size(theme.text_emphasis)
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .children((!text.is_empty()).then(|| {
                div()
                    .flex_none()
                    .max_w_full()
                    .line_clamp(2)
                    .line_height(px(20.))
                    .text_color(theme.text_secondary)
                    .child(text)
            }))
            .children(link);
        with_effect(
            words,
            Effect::new()
                .opacity(arrived)
                .translate(point(px(0.), px(4.) * (1. - arrived))),
        )
    }

    /// For when the wrong person scanned it.
    fn other_account(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let handle = window
            .use_keyed_state("login-other-focus", cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();
        let ring = focus_ring(&handle, px(4.), window, cx);
        let theme = cx.theme();
        let lit = theme.text;
        div()
            .id("login-other")
            .relative()
            .flex_none()
            .px(px(6.))
            .py(px(2.))
            .cursor_pointer()
            .line_height(px(18.))
            .text_size(theme.text_small)
            .text_color(theme.text_secondary)
            .hover(move |style| style.text_color(lit).underline())
            .track_focus(&handle.tab_stop(true))
            .key_context(focus::PRESSED)
            .on_click(cx.listener(|this, _, _, cx| this.ask(cx)))
            .child("换个账号")
            .children(ring)
    }

    fn head(&self, cx: &App) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let title = self
            .ended
            .as_ref()
            .map_or("登录".into(), |ended| ended.title.clone());
        div()
            .flex_none()
            .pt(px(21.))
            .px(px(48.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(2.))
            .child(
                div()
                    .max_w_full()
                    .truncate()
                    .text_size(theme.text_section)
                    .line_height(px(24.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .children(self.ended.as_ref().map(|ended| {
                let line = div().max_w_full().text_color(theme.text_secondary);
                match &ended.name {
                    Some(name) => line
                        .flex()
                        .child(div().min_w_0().truncate().child(name.clone()))
                        .child(div().flex_none().child(ended.text.clone())),
                    // What the service says may take more than a line.
                    None => line.text_center().line_clamp(2).child(ended.text.clone()),
                }
            }))
    }

    /// What there is without an account, and the way to that.
    fn foot(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let line = |icon: IconName, size: f32, text: &'static str| {
            div()
                .flex()
                .items_center()
                .gap(px(7.))
                .child(
                    div()
                        .flex_none()
                        .w(px(14.))
                        .flex()
                        .justify_center()
                        .child(Icon::new(icon).size(px(size))),
                )
                .child(text)
        };
        let foot = div()
            .flex_none()
            .mx(px(20.))
            .pt(px(14.))
            .pb(px(17.))
            .border_t_1()
            .border_color(theme.divider)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(16.))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .line_height(px(18.))
                    .text_size(theme.text_small)
                    .text_color(theme.text_secondary)
                    .child(line(IconName::Check, 14., "搜索、歌单、排行榜和本地音乐"))
                    .child(
                        line(IconName::Lock, 13., "我的歌单、收藏和每日推荐要登录")
                            .text_color(theme.text_tertiary),
                    ),
            );
        // Its room stays, so that nothing else moves.
        if matches!(self.stage, Stage::Done(_)) {
            return foot.invisible();
        }
        foot.child(
            Button::new("login-later", "先不登录")
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close(cx))),
        )
    }

    fn sign_out(&self, cx: &mut Context<Self>) -> ConfirmDialog {
        let this = cx.weak_entity();
        ConfirmDialog::new("sign-out", self.leaving)
            .title("退出登录？")
            .description("下载的歌和设置留在这台电脑上，歌单和收藏下次登录还在。")
            .confirm_label("退出登录")
            .on_confirm(|_, cx| change_account(Change::SignOut, cx))
            .on_close(move |_, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.leaving = false;
                    cx.notify();
                });
            })
    }
}

impl Render for LoginLayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        let close = IconButton::new("login-close", IconName::X)
            .size(px(28.))
            .icon_size(px(16.))
            .tooltip("关闭")
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close(cx)));
        let label = self
            .ended
            .as_ref()
            .map_or("登录".into(), |ended| ended.title.clone());
        let overlay = Overlay::new("login", self.open, label)
            .size(SIZE.0, SIZE.1)
            .on_close(move |_, cx| {
                let _ = this.update(cx, |this, cx| this.close(cx));
            })
            // The first one Tab comes to.
            .child(div().absolute().right(px(11.)).top(px(11.)).child(close))
            .child(
                div()
                    .id("login-content")
                    .size_full()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .child(self.head(cx))
                    .child(
                        div()
                            .flex_1()
                            .flex_shrink_0()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .child(self.card(window, cx))
                            .child(self.saying(window, cx)),
                    )
                    .child(self.foot(cx)),
            );
        let root = div().child(overlay).child(self.sign_out(cx));
        #[cfg(feature = "devtools")]
        let state = (self.open, self.stage.name());
        #[cfg(not(feature = "devtools"))]
        let state = (self.open, "");
        ComponentUse::new(&META)
            .props(|| format!("open={} stage={}", state.0, state.1))
            .tag(root)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lapis_model::{Artwork, Membership, UserId};

    fn somebody() -> Option<Account> {
        Some(Account {
            user: UserRef {
                id: UserId(1),
                name: "猫".into(),
                avatar: Artwork::None,
            },
            membership: Membership::None,
        })
    }

    #[test]
    fn the_service_has_the_first_word_about_an_ended_session() {
        let end = SessionEnd {
            title: Some("你已被移出".into()),
            message: Some("设备太多了".into()),
            ..SessionEnd::default()
        };
        let ended = Ended::new(end, somebody());
        assert_eq!((&*ended.title, &*ended.text), ("你已被移出", "设备太多了"));
        assert_eq!(ended.name, None);
    }

    #[test]
    fn another_device_is_not_said_to_go_on_as_before() {
        let of = |cause| {
            let end = SessionEnd {
                cause,
                ..SessionEnd::default()
            };
            Ended::new(end, somebody())
        };
        let usual = of(SessionEndCause::Unknown);
        assert_eq!(usual.name.as_deref(), Some("猫"));
        assert_eq!(&*usual.title, "登录失效了");
        let moved = of(SessionEndCause::OtherDevice);
        assert_eq!(moved.name, None);
        assert_ne!(moved.text, usual.text);
    }

    #[test]
    fn says_what_the_service_says_unless_nothing_can_be_done_with_it() {
        let error = |kind, notice: Option<&str>| {
            let mut error = Error::new(kind, "detail");
            error.notice = notice.map(Into::into);
            Stage::failed(&error)
        };
        assert_eq!(error(ErrorKind::Offline, Some("x")), Stage::Offline);
        assert_eq!(
            error(ErrorKind::Server, Some("维护中")),
            Stage::Failed("维护中".into())
        );
        let Stage::Failed(text) = error(ErrorKind::Verification, Some("请完成验证")) else {
            panic!("it fails");
        };
        assert!(text.contains("官方客户端"));
    }
}
