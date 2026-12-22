use gpui::{Context, Window};

use lapis_store::settings::Shortcut;

use super::Shows;
use super::item::Group;

pub struct Content;

impl Content {
    pub fn new(_: &mut Window, _: &mut Context<Self>) -> Self {
        Self
    }
}

impl Shows for Content {
    fn groups(&mut self, _: &mut Window, _: &mut Context<Self>) -> Vec<Group> {
        Vec::new()
    }
}

/// The way it is written for people.
pub fn written(shortcut: &Shortcut) -> String {
    shortcut.to_string().replace('+', " + ")
}
