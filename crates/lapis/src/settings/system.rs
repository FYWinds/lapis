//! Starting and closing the app, and how it appears in the rest of the system.

use gpui::{Context, Window};
use lapis_store::settings::CloseButton;

use super::item::{Group, Item, setting};
use super::{Shows, is_open, parts};
use crate::desktop::autostart::{self, Autostart};
use crate::text::{common, settings_system as text};

pub struct Content;

impl Content {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Autostart>(|_, cx| cx.notify()).detach();
        cx.observe_window_activation(window, |_, window, cx| {
            // The user may have changed autostart in the Task Manager.
            if window.is_window_active() && is_open(cx) {
                autostart::look(cx);
            }
        })
        .detach();
        Self
    }
}

impl Shows for Content {
    fn groups(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let now = parts::now(cx).system.clone();
        let autostart = Item::switch("autostart", text::autostart(), setting!(system.autostart))
            .hint(if autostart::is_turned_off(cx) {
                text::autostart_turned_off()
            } else {
                ""
            })
            .words(text::autostart_words());
        let hidden = Item::switch(
            "start-hidden",
            text::start_hidden(),
            setting!(system.start_hidden),
        )
        .words(text::start_hidden_words())
        .dim(!now.autostart);
        let close_button = Item::segments(
            "close-button",
            text::close_button(),
            setting!(system.close_button),
            &[
                (CloseButton::Hide, text::close_button_to_tray()),
                (CloseButton::Quit, common::quit()),
            ],
        )
        .words(text::close_button_words());
        let progress = Item::switch(
            "taskbar-progress",
            text::taskbar_progress(),
            setting!(system.taskbar_progress),
        )
        .hint(text::taskbar_progress_hint())
        .words(text::taskbar_progress_words());

        let web_links = Item::switch("web-links", text::web_links(), setting!(system.web_links))
            .hint(text::web_links_hint())
            .words(text::web_links_words());

        let songs = Item::switch(
            "notify-song",
            text::notify_song(),
            setting!(system.notify_song),
        )
        .hint(text::notify_song_hint())
        .words(text::notify_song_words());
        let downloads = Item::switch(
            "notify-download",
            text::notify_download(),
            setting!(system.notify_download),
        )
        .words(text::notify_download_words());

        vec![
            Group::titled(text::start_and_close())
                .item(autostart)
                .item(hidden)
                .item(close_button),
            Group::titled(text::taskbar()).item(progress),
            Group::titled(text::notices()).item(songs).item(downloads),
            Group::titled(text::browser()).item(web_links),
        ]
    }

    fn entered(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        autostart::look(cx);
    }
}
