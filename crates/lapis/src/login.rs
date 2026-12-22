//! Signing in: a code to scan with the phone, everything that can come of it,
//! and the question before signing out.

mod code;
mod qr_code;

use gpui::{
    App, ClickEvent, Context, Entity, FontWeight, IntoElement, Render, SharedString, Subscription,
    Window, div, prelude::*, px,
};
use lapis_model::{Account, SessionEnd, SessionEndCause};
use lapis_ui::{
    ActiveTheme, Button, ComponentMeta, ComponentUse, ConfirmDialog, Icon, IconButton, IconName,
    Overlay, Toast, component_meta, toast,
};

pub use self::code::{CodeLogin, SignedIn, link};
use crate::app::session;
use crate::engine::Change;
use crate::shell::installed;
use crate::text::{common, login};

static META: ComponentMeta = component_meta!("Login");

const SIZE: (f32, f32) = (400., 470.);

/// Opens the way to sign in. Nothing happens if it is open.
pub fn open(cx: &mut App) {
    installed::with(cx, |this: &mut LoginLayer, cx| this.open(None, cx));
}

/// Tells whoever was signed in that they no longer are, and how to come back.
pub fn session_ended(end: SessionEnd, who: Option<Account>, cx: &mut App) {
    installed::with(cx, |this: &mut LoginLayer, cx| {
        this.leaving = false;
        this.open(Some(Ended::new(end, who)), cx);
    });
}

/// Asks whether to sign out, and does it.
pub fn leave(cx: &mut App) {
    installed::with(cx, |this: &mut LoginLayer, cx| {
        this.leaving = true;
        cx.notify();
    });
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
            (None, SessionEndCause::OtherDevice, _) => (None, login::ended_new_device().into()),
            (None, _, Some(name)) => (Some(name), login::ended_after_name().into()),
            (None, _, None) => (None, login::ended_again().into()),
        };
        Self {
            title: end.title.map_or(login::ended().into(), Into::into),
            name,
            text,
        }
    }
}

/// Lies over the shell, and shows nothing most of the time.
pub struct LoginLayer {
    open: bool,
    ended: Option<Ended>,
    code: Entity<CodeLogin>,
    leaving: bool,
    _watching: [Subscription; 2],
}

impl LoginLayer {
    pub fn new(cx: &mut Context<Self>) -> Self {
        installed::set(cx);
        let code = cx.new(|_| CodeLogin::new());
        Self {
            open: false,
            ended: None,
            leaving: false,
            _watching: [
                cx.observe(&code, |_, _, cx| cx.notify()),
                cx.subscribe(&code, |this, _, _: &SignedIn, cx| this.close(cx)),
            ],
            code,
        }
    }

    fn open(&mut self, ended: Option<Ended>, cx: &mut Context<Self>) {
        if self.open && ended.is_none() {
            return;
        }
        let was_open = std::mem::replace(&mut self.open, true);
        self.ended = ended;
        if !was_open {
            self.code.update(cx, CodeLogin::start);
        }
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if !std::mem::replace(&mut self.open, false) {
            return;
        }
        self.code.update(cx, |code, _| code.stop());
        if self.code.read(cx).is_done() {
            toast(cx, Toast::new(login::signed_in()).icon(IconName::Check));
        }
        cx.notify();
    }

    fn head(&self, cx: &App) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let title = self
            .ended
            .as_ref()
            .map_or(common::sign_in().into(), |ended| ended.title.clone());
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
                    .child(line(IconName::Check, 14., login::without()))
                    .child(
                        line(IconName::Lock, 13., login::needed()).text_color(theme.text_tertiary),
                    ),
            );
        // Its room stays, so that nothing else moves.
        if self.code.read(cx).is_done() {
            return foot.invisible();
        }
        foot.child(
            Button::new("login-later", common::not_now_sign_in())
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close(cx))),
        )
    }

    fn sign_out(&self, cx: &mut Context<Self>) -> ConfirmDialog {
        let this = cx.weak_entity();
        ConfirmDialog::new("sign-out", self.leaving)
            .title(login::leave())
            .description(login::leave_text())
            .confirm_label(common::sign_out())
            .on_confirm(|_, cx| session::change(Change::SignOut, cx))
            .on_close(move |_, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.leaving = false;
                    cx.notify();
                });
            })
    }

    fn content(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let close = IconButton::new("login-close", IconName::X)
            .size(px(28.))
            .icon_size(px(16.))
            .tooltip(common::close())
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close(cx)));
        div()
            .size_full()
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
                            .child(self.code.clone()),
                    )
                    .child(self.foot(cx)),
            )
    }
}

impl Render for LoginLayer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (this, closing) = (cx.entity(), cx.weak_entity());
        let label = self
            .ended
            .as_ref()
            .map_or(common::sign_in().into(), |ended| ended.title.clone());
        let overlay = Overlay::new("login", self.open, label)
            .size(SIZE.0, SIZE.1)
            .on_close(move |_, cx| {
                let _ = closing.update(cx, |this, cx| this.close(cx));
            })
            .content(move |_, cx| this.update(cx, |this, cx| this.content(cx)));
        let root = div().child(overlay).child(self.sign_out(cx));
        let state = (self.open, self.code.read(cx).stage());
        ComponentUse::new(&META)
            .props(|| format!("open={} stage={}", state.0, state.1))
            .tag(root)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lapis_model::{Artwork, Membership, UserId, UserRef};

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
        assert_eq!(&*usual.title, login::ended());
        let moved = of(SessionEndCause::OtherDevice);
        assert_eq!(moved.name, None);
        assert_ne!(moved.text, usual.text);
    }
}
