//! The code to scan with the phone, and everything that can come of it. The
//! sign-in dialog shows it, and so does the first start.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AsyncApp, ClickEvent, Context, Div, Effect, ElementId, EventEmitter,
    FontWeight, IntoElement, Render, SharedString, Stateful, Task, WeakEntity, Window, div, point,
    prelude::*, px, rgb, transparent_black, white, with_effect,
};
use gpui_base::transition;
use lapis_model::{Error, ErrorKind, LoginStep, UserRef};
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, Icon, IconName, Spinner, focus, focus_ring, motion,
};

use crate::app::session;
use crate::engine::Change;
use crate::login::qr_code::QrCode;
use crate::services::services;
use crate::shell::account::avatar;
use crate::text::{common, login};

/// The square with the code.
const CARD: f32 = 208.;
/// Room for three lines, whatever is said, so that the square never moves.
const SAYING: f32 = 78.;
const PICTURE: f32 = 92.;
/// How long it can be seen that it worked.
const DONE: Duration = Duration::from_millis(1_300);
/// How fast what is on the square changes.
const CHANGE: Duration = Duration::from_millis(300);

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
            (ErrorKind::Verification, _) => Self::Failed(login::verify_first().into()),
            (_, Some(notice)) => Self::Failed(notice.clone().into()),
            _ => Self::Failed(login::no_answer().into()),
        }
    }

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

/// Somebody did sign in, and it could be seen for a moment.
pub struct SignedIn;

/// The square with the code and the lines under it.
pub struct CodeLogin {
    stage: Stage,
    /// When the stage changed. The one it begins with does not move in.
    since: Option<Instant>,
    /// The latest code; it stays for as long as it takes to fade away.
    code: Option<Rc<QrCode>>,
    /// Follows the code. The service is no longer asked once it is dropped.
    following: Task<()>,
    /// Counts how often it began: what changes on the square does not go on
    /// from where it was the last time.
    times: usize,
}

impl EventEmitter<SignedIn> for CodeLogin {}

impl CodeLogin {
    pub fn new() -> Self {
        Self {
            stage: Stage::Asking,
            since: None,
            code: None,
            following: Task::ready(()),
            times: 0,
        }
    }

    /// Begins anew, with another code.
    pub fn start(&mut self, cx: &mut Context<Self>) {
        self.code = None;
        self.times += 1;
        self.ask(cx);
        self.since = None;
    }

    /// Whoever scans the code after this scans it in vain.
    pub fn stop(&mut self) {
        self.following = Task::ready(());
    }

    pub fn is_done(&self) -> bool {
        matches!(self.stage, Stage::Done(_))
    }

    pub fn stage(&self) -> &'static str {
        self.stage.name()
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
        let code = cx
            .update(|cx| services(cx).ask(|it| it.login_code()))
            .await?;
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
            let step = cx.update(|cx| services(cx).ask(|it| it.login_step(&code)));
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
                        session::change(Change::SignedIn(account), cx);
                        this.show(Stage::Done(user), cx);
                    });
                    cx.background_executor().timer(DONE).await;
                    let _ = this.update(cx, |_, cx| cx.emit(SignedIn));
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
                .child(Self::again(common::retry(), cx))
                .into_any_element()
        };
        Some(match &self.stage {
            Stage::Waiting => return None,
            Stage::Asking => Spinner::new(px(22.), spinning).into_any_element(),
            Stage::Scanned(user) => avatar(user, PICTURE, window, cx).into_any_element(),
            Stage::Over { scanned: false } => {
                Self::again(login::expired_renew(), cx).into_any_element()
            }
            Stage::Over { scanned: true } => {
                Self::again(login::declined_again(), cx).into_any_element()
            }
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
        let link = matches!(self.stage, Stage::Scanned(_)).then(|| {
            link(
                "login-other",
                common::change_account(),
                cx.listener(|this, _: &ClickEvent, _, cx| this.ask(cx)),
                window,
                cx,
            )
        });
        let title = |name: Option<&UserRef>, rest: SharedString| {
            let name = name.map(|user| {
                let name = SharedString::from(user.name.clone());
                div().min_w_0().truncate().child(name)
            });
            let rest = (!rest.is_empty()).then(|| div().flex_none().child(rest));
            div().max_w_full().flex().children(name).children(rest)
        };
        let (title, text): (Div, SharedString) = match &self.stage {
            Stage::Asking => (title(None, login::getting_code().into()), "".into()),
            Stage::Waiting => (title(None, login::scan().into()), login::scan_hint().into()),
            Stage::Scanned(user) => (title(Some(user), "".into()), login::confirm().into()),
            Stage::Over { scanned: false } => (title(None, login::expired().into()), "".into()),
            Stage::Over { scanned: true } => (
                title(None, login::declined().into()),
                login::declined_hint().into(),
            ),
            Stage::Offline => (
                title(None, login::offline().into()),
                login::offline_hint().into(),
            ),
            Stage::Failed(text) => (title(None, login::failed().into()), text.clone()),
            Stage::Done(user) => (title(Some(user), login::done().into()), "".into()),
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
}

impl Render for CodeLogin {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .items_center()
            .child(self.card(window, cx))
            .child(self.saying(window, cx))
    }
}

/// A few words to click under something.
pub fn link(
    id: &'static str,
    label: &'static str,
    act: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let handle = window
        .use_keyed_state(id, cx, |_, cx| cx.focus_handle())
        .read(cx)
        .clone();
    let ring = focus_ring(&handle, px(4.), window, cx);
    let theme = cx.theme();
    let lit = theme.text;
    div()
        .id(id)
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
        .on_click(act)
        .child(label)
        .children(ring)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(
            error(ErrorKind::Verification, Some("请完成验证")),
            Stage::Failed(login::verify_first().into())
        );
    }
}
