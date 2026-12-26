//! The signed-in account as the interface shows it, and the actions that require
//! one.

use gpui::{
    App, Context, IntoElement, ParentElement as _, Render, SharedString, Styled as _, Subscription,
    Window, div, px,
};
use lapis_model::{Account, Membership, UserRef};
use lapis_store::settings::Theme;
use lapis_ui::metrics::CAPSULE;
use lapis_ui::{
    ActiveTheme, Avatar, Badge, BadgeTone, CoverArt, DropdownMenu, GlassButton, IconName, Menu,
    MenuItem,
};

use crate::data::artwork;
use crate::services::services;
use crate::shell::{navigator, route::Route};
use crate::text::{common, shell_account as text};
use crate::{login, settings};

/// An action that requires signing in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// Like a song.
    Like,
    /// Like a comment.
    Thumb,
    Reply,
    /// Save a playlist or an album, or add a song to a playlist.
    Keep,
    /// Follow a user or an artist.
    Follow,
    /// Subscribe to a podcast.
    Subscribe,
    /// Send a private message.
    Message,
}

pub fn is_signed_in(cx: &App) -> bool {
    services(cx).library.read(cx).user().is_some()
}

/// Returns why `act` is unavailable right now, for the button's `locked`.
pub fn locked(act: Act, cx: &App) -> Option<SharedString> {
    if is_signed_in(cx) {
        return None;
    }
    let why = match act {
        Act::Like => text::sign_in_to_like(),
        Act::Thumb => text::sign_in_to_thumb(),
        Act::Reply => text::sign_in_to_reply(),
        Act::Keep => text::sign_in_to_save(),
        Act::Follow => text::sign_in_to_follow(),
        Act::Subscribe => text::sign_in_to_subscribe(),
        Act::Message => text::sign_in_to_message(),
    };
    Some(why.into())
}

/// Disables a menu item while nobody is signed in.
pub fn needs_account(item: MenuItem, cx: &App) -> MenuItem {
    if is_signed_in(cx) {
        item
    } else {
        item.disabled(true).hint(common::needs_account())
    }
}

/// The badge after another user's name. The service only tells whether they are a
/// member, not at which level.
pub fn member() -> Badge {
    Badge::new(common::member()).tone(BadgeTone::Accent)
}

/// The badge after the name of the signed-in account.
pub fn membership(level: Membership) -> Option<Badge> {
    match level {
        Membership::None => None,
        Membership::Vip => Some(Badge::new("VIP").tone(BadgeTone::Accent)),
        Membership::Svip => Some(Badge::new("SVIP").tone(BadgeTone::Gold)),
    }
}

/// The user's avatar, or the first letter of their name until it has loaded.
pub fn avatar(user: &UserRef, size: f32, window: &mut Window, cx: &mut App) -> Avatar {
    let avatar = Avatar::new(px(size)).name(user.name.clone());
    match artwork::cover(&user.avatar, user.id.0, px(size), window, cx) {
        CoverArt::Picture { image, .. } => avatar.image(image),
        _ => avatar,
    }
}

/// The capsule at the right end of the top bar. Shows the account and opens its
/// menu, or offers to sign in.
pub struct AccountCapsule {
    _watching: Subscription,
}

impl AccountCapsule {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let library = services(cx).library.clone();
        Self {
            _watching: cx.observe(&library, |_, _, cx| cx.notify()),
        }
    }
}

impl Render for AccountCapsule {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let account = services(cx).library.read(cx).user().cloned();
        // Use the same button in both states so that it keeps the focus.
        let capsule = GlassButton::new("account", px(CAPSULE / 2.))
            .h(px(CAPSULE))
            .pl(px(6.))
            .pr(px(12.))
            .flex()
            .items_center()
            .gap(px(8.))
            .text_color(cx.theme().text_secondary);
        let Some(Account {
            user, membership, ..
        }) = account
        else {
            return capsule
                .child(Avatar::new(px(24.)))
                .child(text::signed_out())
                .on_click(|_, _, cx| login::open(cx))
                .into_any_element();
        };
        let name = div()
            .max_w(px(96.))
            .truncate()
            .child(SharedString::from(user.name.clone()));
        let capsule = capsule
            .child(avatar(&user, 24., window, cx))
            .child(name)
            .children(self::membership(membership));
        let me = user.id;
        DropdownMenu::new("account-menu", capsule, move |_, cx| {
            Menu::new()
                .item(
                    MenuItem::new(common::my_page())
                        .icon(IconName::User)
                        .on_select(move |_, cx| navigator::go(Route::Person(me), cx)),
                )
                .item(appearance_item(cx))
                .item(
                    MenuItem::new(common::settings())
                        .icon(IconName::Settings)
                        .hint("Ctrl ,")
                        .on_select(|_, cx| settings::open(cx)),
                )
                .separator()
                .item(
                    MenuItem::new(common::sign_out())
                        .icon(IconName::LogOut)
                        .on_select(|_, cx| login::leave(cx)),
                )
        })
        .into_any_element()
    }
}

/// Each click switches to the next mode, and the menu stays open.
fn appearance_item(cx: &App) -> MenuItem {
    // The menu is rebuilt right after a click, before the new colors are applied,
    // so this must not read the mode from the colors in use.
    let (icon, name, next) = match services(cx).settings.read(cx).appearance.theme {
        Theme::System => (IconName::Monitor, common::follow_system(), Theme::Light),
        Theme::Light => (IconName::Sun, common::light(), Theme::Dark),
        Theme::Dark => (IconName::Moon, common::dark(), Theme::System),
    };
    MenuItem::new(text::appearance())
        .icon(icon)
        .hint(name)
        .stays()
        .on_select(move |_, cx| {
            settings::change(cx, |settings| settings.appearance.theme = next);
        })
}
