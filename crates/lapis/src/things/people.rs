//! Other users, wherever they are listed.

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

/// Among whom somebody is listed.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Among {
    Found,
    /// Those somebody follows.
    Friends,
}

impl Among {
    /// How high a row is.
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

/// Whether the account follows somebody, also when that changed since a page
/// was told.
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

/// Follows somebody or no longer does, and tells which of both it is. In a
/// list if `among` is given.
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

/// Somebody in a grid of [rows](CardShape::Row): their picture says little,
/// following them is what one does.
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

/// Such a row while nobody is known.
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

/// What shape the cells of such a grid have.
pub const SHAPE: CardShape = CardShape::Row;
