//! Rows and follow buttons for other users.

use gpui::{
    App, ElementId, FontWeight, IntoElement, Pixels, SharedString, Window, div, prelude::*, px,
};
use lapis_model::Person;
use lapis_ui::format::count;
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, CardShape, ContextMenu, Ground, Grounded, IconName,
    Skeleton,
};

use crate::data::collection;
use crate::services::services;
use crate::shell::account::{self, Act};
use crate::shell::navigator;
use crate::shell::route::Route;
use crate::text::{common, things as text};
use crate::things::{self, Thing};

/// The kind of list a user appears in.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Among {
    Found,
    /// The users that somebody follows.
    Friends,
}

impl Among {
    /// The height of a row.
    pub fn row(self) -> f32 {
        match self {
            Self::Found => 64.,
            Self::Friends => 66.,
        }
    }

    fn picture(self) -> f32 {
        match self {
            Self::Found => 48.,
            Self::Friends => 44.,
        }
    }
}

/// Whether the account follows this user, including changes made since the page
/// was loaded.
pub fn is_followed(person: &Person, cx: &App) -> bool {
    let people = services(cx).collection.read(cx).shelf::<Person>();
    account::is_signed_in(cx) && people.changed(person.user.id.0).unwrap_or(person.followed)
}

pub fn is_me(person: &Person, cx: &App) -> bool {
    let library = services(cx).library.read(cx);
    library
        .user()
        .is_some_and(|me| me.user.id == person.user.id)
}

/// Follows or unfollows a user, and shows the current state. `among` is set for
/// buttons in a list.
pub fn follow_button(person: &Person, among: Option<Among>, cx: &App) -> Button {
    let is_followed = is_followed(person, cx);
    let (icon, label) = match (is_followed, person.follows_back) {
        (true, true) if among != Some(Among::Found) => {
            (IconName::Check, text::following_each_other())
        }
        (true, _) => (IconName::Check, text::following()),
        (false, _) => (IconName::Plus, common::follow()),
    };
    let person = person.clone();
    let button = Button::new("follow", label)
        .when(among != Some(Among::Found), |button| button.icon(icon))
        .locked(account::locked(Act::Follow, cx))
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            collection::keep(person.clone(), !is_followed, cx);
        });
    if among.is_some() {
        button.small()
    } else if is_followed {
        button
    } else {
        button.variant(ButtonVariant::Primary)
    }
}

/// A user in a grid of [rows](CardShape::Row). The avatar says little, so the
/// follow button is the main action.
pub fn row(
    person: &Person,
    among: Among,
    width: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let id = person.user.id;
    let picture = account::avatar(&person.user, among.picture(), window, cx);
    let follow = (!is_me(person, cx)).then(|| follow_button(person, Some(among), cx));
    let line = match (&person.signature, person.fan_count) {
        (Some(signature), _) => SharedString::from(signature.clone()),
        (None, Some(fans)) => text::fans(count(fans)).into(),
        (None, None) => SharedString::default(),
    };
    let thing = Thing::from(person);
    let theme = cx.theme();
    let name = ElementId::NamedInteger("person".into(), id.0);
    let row = div()
        .id(name.clone())
        .w(width + px(16.))
        .mx(px(-8.))
        .h(px(among.row()))
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(12.))
        .ground(Ground::new(theme.radius_md).hover(theme.hover))
        .cursor_pointer()
        .on_click(move |_, _, cx| navigator::go(Route::Person(id), cx))
        .child(picture)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(1.))
                .child(
                    div()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(SharedString::from(person.user.name.clone())),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(theme.text_small)
                        .text_color(theme.text_secondary)
                        .child(line),
                ),
        )
        .children(follow);
    ContextMenu::new((name, "menu"), row, move |_, cx| things::menu(&thing, cx))
}

/// A placeholder row, shown while the users are loading.
pub fn pending(among: Among, width: Pixels, index: usize) -> impl IntoElement {
    const NAMES: [f32; 4] = [90., 120., 76., 104.];
    let name = NAMES[index % NAMES.len()];
    let bar = |bar: Skeleton, height: f32| bar.h(px(height)).rounded_full();
    div()
        .w(width)
        .h(px(among.row()))
        .flex()
        .items_center()
        .gap(px(12.))
        .child(
            Skeleton::new()
                .flex_none()
                .size(px(among.picture()))
                .rounded_full(),
        )
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(bar(Skeleton::new().w(px(name)), 11.))
                .child(bar(Skeleton::new().w(px(name * 1.4)), 9.)),
        )
}

/// The card shape of the cells in such a grid.
pub const SHAPE: CardShape = CardShape::Row;
