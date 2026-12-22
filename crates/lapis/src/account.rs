//! Who is signed in, as the interface shows it, and what cannot be done while
//! nobody is.

use gpui::{
    App, Context, IntoElement, ParentElement as _, Render, SharedString, Styled as _, Subscription,
    Window, div, px,
};
use lapis_model::{Account, Membership, UserRef};
use lapis_store::settings::Theme;
use lapis_ui::metrics::CAPSULE;
use lapis_ui::{
    ActiveTheme, AppearanceMode, Avatar, Badge, BadgeTone, CoverArt, DropdownMenu, GlassButton,
    IconName, Menu, MenuItem,
};

use crate::{
    artwork, login, navigator,
    route::Route,
    services::{self, services},
    settings,
};

/// What only somebody who is signed in can do.
#[allow(dead_code, reason = "the pages that need the others are not built yet")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// A song.
    Like,
    /// A comment.
    Thumb,
    Reply,
    /// A playlist, an album, or a song in a playlist.
    Keep,
    /// A person.
    Follow,
    /// A podcast.
    Subscribe,
}

pub fn is_signed_in(cx: &App) -> bool {
    services(cx).library.read(cx).user().is_some()
}

/// Why this cannot be done now, for `locked` of the button that does it.
pub fn locked(act: Act, cx: &App) -> Option<SharedString> {
    if is_signed_in(cx) {
        return None;
    }
    let why = match act {
        Act::Like => "登录后才能喜欢",
        Act::Thumb => "登录后才能点赞",
        Act::Reply => "登录后才能回复",
        Act::Keep => "登录后才能收藏",
        Act::Follow => "登录后才能关注",
        Act::Subscribe => "登录后才能订阅",
    };
    Some(why.into())
}

/// An item of a menu that only works while somebody is signed in.
pub fn needs_account(item: MenuItem, cx: &App) -> MenuItem {
    if is_signed_in(cx) {
        item
    } else {
        item.disabled(true).hint("登录后可用")
    }
}

/// The mark behind the name of anybody else: of them it is only known whether
/// they are a member at all.
pub fn member() -> Badge {
    Badge::new("会员").tone(BadgeTone::Accent)
}

/// The mark behind the name of the account.
pub fn membership(level: Membership) -> Option<Badge> {
    match level {
        Membership::None => None,
        Membership::Vip => Some(Badge::new("VIP").tone(BadgeTone::Accent)),
        Membership::Svip => Some(Badge::new("SVIP").tone(BadgeTone::Gold)),
    }
}

/// The picture of a user, or the first letter of their name until it is there.
pub fn avatar(user: &UserRef, size: f32, window: &mut Window, cx: &mut App) -> Avatar {
    let avatar = Avatar::new(px(size)).name(user.name.clone());
    match artwork::cover(&user.avatar, user.id.0, px(size), window, cx) {
        CoverArt::Picture(picture) => avatar.image(picture),
        _ => avatar,
    }
}

/// The capsule at the right end of the top bar: who is signed in, and the menu
/// that belongs to that; or the way to sign in.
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
        // The same button in both cases, so that the focus stays on it.
        let capsule = GlassButton::new("account", px(CAPSULE / 2.))
            .h(px(CAPSULE))
            .pl(px(6.))
            .pr(px(12.))
            .flex()
            .items_center()
            .gap(px(8.))
            .text_color(cx.theme().text_secondary);
        let Some(Account { user, membership }) = account else {
            return capsule
                .child(Avatar::new(px(24.)))
                .child("未登录")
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
                    MenuItem::new("我的主页")
                        .icon(IconName::User)
                        .on_select(move |_, cx| navigator::go(Route::Person(me), cx)),
                )
                .item(appearance_item(cx))
                .item(
                    MenuItem::new("设置")
                        .icon(IconName::Settings)
                        .hint("Ctrl ,")
                        .on_select(|_, cx| settings::open(cx)),
                )
                .separator()
                .item(
                    MenuItem::new("退出登录")
                        .icon(IconName::LogOut)
                        .on_select(|_, cx| login::leave(cx)),
                )
        })
        .into_any_element()
    }
}

/// Each click goes on to the next one, and the menu stays for more.
fn appearance_item(cx: &App) -> MenuItem {
    let (icon, name, next) = match cx.theme().mode {
        AppearanceMode::System => (IconName::Monitor, "跟随系统", AppearanceMode::Light),
        AppearanceMode::Light => (IconName::Sun, "浅色", AppearanceMode::Dark),
        AppearanceMode::Dark => (IconName::Moon, "深色", AppearanceMode::System),
    };
    MenuItem::new("深浅色")
        .icon(icon)
        .hint(name)
        .stays()
        .on_select(move |_, cx| set_appearance(next, cx))
}

/// Changes the colours of the whole interface, from now on.
fn set_appearance(mode: AppearanceMode, cx: &mut App) {
    let theme = match mode {
        AppearanceMode::System => Theme::System,
        AppearanceMode::Dark => Theme::Dark,
        AppearanceMode::Light => Theme::Light,
    };
    let preferences = services(cx).engine.preferences();
    preferences.update(|settings| settings.appearance.theme = theme);
    // The menu is drawn again before anybody is told of the change.
    services::apply_looks(cx);
}
