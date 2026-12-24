//! Global access to views that exist only once, for actions, menus and other
//! views.

use gpui::{App, Context, Entity, Global, WeakEntity};

struct Installed<T>(WeakEntity<T>);

impl<T: 'static> Global for Installed<T> {}

pub fn set<T: 'static>(cx: &mut Context<T>) {
    let this = Installed(cx.weak_entity());
    cx.set_global(this);
}

pub fn get<T: 'static>(cx: &App) -> Option<Entity<T>> {
    cx.try_global::<Installed<T>>()?.0.upgrade()
}

/// Updates the view, if it exists.
pub fn with<T: 'static>(cx: &mut App, then: impl FnOnce(&mut T, &mut Context<T>)) {
    if let Some(it) = get(cx) {
        it.update(cx, then);
    }
}
