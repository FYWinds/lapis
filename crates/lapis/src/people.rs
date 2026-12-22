//! Other users, wherever they are listed.

use gpui::{
    App, ElementId, FontWeight, IntoElement, Pixels, SharedString, Window, div, prelude::*, px,
};
use lapis_model::Person;
use lapis_ui::format::count;
use lapis_ui::{ActiveTheme, Button, CardShape, ContextMenu, Skeleton};

use crate::account::{self, Act};
use crate::route::Route;
use crate::services::services;
use crate::things::{self, Thing};
use crate::{collection, navigator};

pub const ROW: f32 = 64.;
const PICTURE: f32 = 48.;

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

/// Somebody in a grid of [rows](CardShape::Row): their picture says little,
/// following them is what one does.
pub fn row(
    person: &Person,
    width: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let id = person.user.id;
    let picture = account::avatar(&person.user, PICTURE, window, cx);
    let follow = (!is_me(person, cx)).then(|| {
        let is_followed = is_followed(person, cx);
        let person = person.clone();
        Button::new("follow", if is_followed { "已关注" } else { "关注" })
            .small()
            .locked(account::locked(Act::Follow, cx))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                collection::keep(person.clone(), !is_followed, cx);
            })
    });
    let line = match (&person.signature, person.fan_count) {
        (Some(signature), _) => SharedString::from(signature.clone()),
        (None, Some(fans)) => format!("{} 粉丝", count(fans)).into(),
        (None, None) => SharedString::default(),
    };
    let thing = Thing::from(person);
    let theme = cx.theme();
    let hover = theme.hover;
    let name = ElementId::NamedInteger("person".into(), id.0);
    let row = div()
        .id(name.clone())
        .w(width + px(16.))
        .mx(px(-8.))
        .h(px(ROW))
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(12.))
        .rounded(theme.radius_md)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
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
pub fn pending(width: Pixels, index: usize) -> impl IntoElement {
    const NAMES: [f32; 4] = [90., 120., 76., 104.];
    let name = NAMES[index % NAMES.len()];
    let bar = |bar: Skeleton, height: f32| bar.h(px(height)).rounded_full();
    div()
        .w(width)
        .h(px(ROW))
        .flex()
        .items_center()
        .gap(px(12.))
        .child(Skeleton::new().flex_none().size(px(PICTURE)).rounded_full())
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
