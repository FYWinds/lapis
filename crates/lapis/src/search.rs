//! Looking for words from anywhere in the app.

use gpui::{App, Entity, Global};
use lapis_ui::InputState;

use crate::navigator;
use crate::route::Route;

struct Field(Entity<InputState>);

impl Global for Field {}

/// Names the field words are typed into.
pub fn install(field: &Entity<InputState>, cx: &mut App) {
    cx.set_global(Field(field.clone()));
}

/// Searches for this as if it had been typed.
pub fn go(words: &str, cx: &mut App) {
    let Some(Field(field)) = cx.try_global() else {
        return;
    };
    let (field, words) = (field.clone(), words.to_owned());
    navigator::in_window(cx, move |window, cx| {
        field.update(cx, |field, cx| field.set_value(words, window, cx));
        navigator::go(Route::Search, cx);
    });
}
