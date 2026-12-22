//! Dialogs about files: whether to take them off a list, what one of them is,
//! and which song it is.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyView, App, AppContext as _, Context, Entity, Global, IntoElement, Render, SharedString,
    Window, div, prelude::*, px,
};
use gpui_base::SelectableText;
use lapis_files::LocalSong;
use lapis_ui::format::size;
use lapis_ui::{ActiveTheme, Button, ButtonVariant, Checkbox, Dialog, Icon, IconName};

use super::download_folder::{self, Choice};
use super::matching::Matching;
use super::shown;
use crate::app::outside::reveal;
use crate::shell::navigator;
use crate::text::{common, files, files_downloads};

type Then = Rc<dyn Fn(bool, &mut App)>;

/// Taking something off a list, and whether its file goes with it.
#[derive(Clone)]
pub struct Removal {
    pub title: String,
    /// Of the files that are there. Without any there is no choice.
    pub bytes: u64,
    /// The files go as well.
    pub files: bool,
    /// What happens to them, if they stay and if they go.
    pub keep: SharedString,
    pub drop: SharedString,
    pub ok: &'static str,
    pub then: Then,
}

/// What there is to know about a file.
#[derive(Clone)]
pub struct Facts {
    pub rows: Vec<(&'static str, SharedString)>,
    /// Where it is, if it is there.
    pub path: Option<PathBuf>,
}

enum Which {
    Removal(Removal),
    Facts(Facts),
    Folder(Choice),
}

struct FileDialogs {
    which: Option<Which>,
    is_open: bool,
    matching: Option<Entity<Matching>>,
}

struct Installed(Entity<FileDialogs>);

impl Global for Installed {}

fn dialogs(cx: &mut App) -> Entity<FileDialogs> {
    if let Some(Installed(dialogs)) = cx.try_global() {
        return dialogs.clone();
    }
    let dialogs = cx.new(|_| FileDialogs {
        which: None,
        is_open: false,
        matching: None,
    });
    cx.set_global(Installed(dialogs.clone()));
    dialogs
}

/// Is drawn with the other dialogs.
pub fn layer(cx: &mut App) -> AnyView {
    dialogs(cx).into()
}

fn open(which: Which, cx: &mut App) {
    dialogs(cx).update(cx, |this, cx| {
        this.which = Some(which);
        this.is_open = true;
        cx.notify();
    });
}

pub fn remove(removal: Removal, cx: &mut App) {
    open(Which::Removal(removal), cx);
}

pub fn tell(facts: Facts, cx: &mut App) {
    open(Which::Facts(facts), cx);
}

/// Asks whether the files go along into another folder for the downloads.
pub fn take_along(choice: Choice, cx: &mut App) {
    open(Which::Folder(choice), cx);
}

/// Asks which song of the catalogue a file is.
pub fn match_file(song: Arc<LocalSong>, cx: &mut App) {
    navigator::in_window(cx, move |window, cx| {
        let matching = cx.new(|cx| Matching::new(song, window, cx));
        dialogs(cx).update(cx, |this, cx| {
            this.matching = Some(matching);
            cx.notify();
        });
    });
}

impl FileDialogs {
    fn close(&mut self, cx: &mut Context<Self>) {
        self.is_open = false;
        cx.notify();
    }

    fn removal(&self, removal: &Removal, cx: &mut Context<Self>) -> Dialog {
        let theme = cx.theme();
        let note = if removal.files && removal.bytes > 0 {
            removal.drop.clone()
        } else {
            removal.keep.clone()
        };
        let this = cx.entity();
        let toggle = move |files: bool, _: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| {
                if let Some(Which::Removal(removal)) = &mut this.which {
                    removal.files = files;
                    cx.notify();
                }
            });
        };
        let has_files = removal.bytes > 0;
        let choice = has_files.then(|| {
            Checkbox::new("files", removal.files)
                .label(files::recycle_too(size(removal.bytes)))
                .on_change(toggle)
        });
        let body = div().flex().flex_col().gap(px(12.)).children(choice).child(
            div()
                .when(has_files, |note| note.pl(px(26.)))
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .child(note),
        );
        Dialog::new("remove-files", self.is_open)
            .title(removal.title.clone())
            .width(px(420.))
            .child(body)
            .button(
                Button::new("cancel", common::cancel())
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            )
            .button(
                Button::new("remove", removal.ok)
                    .variant(ButtonVariant::Danger)
                    .on_click(cx.listener(|this, _, _, cx| {
                        let Some(Which::Removal(removal)) = &this.which else {
                            return;
                        };
                        let (then, files) = (removal.then.clone(), removal.files);
                        let files = files && removal.bytes > 0;
                        this.close(cx);
                        // It may ask something of this very layer.
                        cx.defer(move |cx| then(files, cx));
                    })),
            )
    }

    fn facts(&self, facts: &Facts, cx: &mut Context<Self>) -> Dialog {
        let theme = cx.theme();
        let quiet = theme.text_tertiary;
        let rows = facts.rows.iter().enumerate().map(|(at, (name, text))| {
            div()
                .flex()
                .gap(px(12.))
                .child(div().w(px(72.)).flex_none().text_color(quiet).child(*name))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .cursor_text()
                        .child(SelectableText::new(("fact", at), text.clone())),
                )
        });
        let body = div().flex().flex_col().gap(px(10.)).children(rows);
        let place = facts.path.clone().map(|path| {
            Button::new("reveal", common::show_in_folder())
                .on_click(move |_, _, cx| reveal(&path, cx))
        });
        let dialog = Dialog::new("file-facts", self.is_open)
            .title(common::file_info())
            .width(px(460.))
            .child(body);
        let dialog = match place {
            Some(place) => dialog.button(place),
            None => dialog,
        };
        dialog.button(
            Button::new("close", files::facts_close())
                .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
        )
    }

    fn folder(&self, choice: &Choice, cx: &mut Context<Self>) -> Dialog {
        let theme = cx.theme();
        let icon = Icon::new(IconName::Folder)
            .size(px(16.))
            .color(theme.text_secondary);
        let place = div()
            .px(px(12.))
            .py(px(10.))
            .flex()
            .items_center()
            .gap(px(10.))
            .rounded(theme.radius_md)
            .bg(theme.ink(0.05))
            .child(icon)
            .child(div().min_w_0().child(shown(&choice.folder)));
        let this = cx.entity();
        let along = Checkbox::new("take-along", choice.takes_along)
            .label(files_downloads::choose_folder_along(choice.files.len()))
            .on_change(move |on, _, cx| {
                this.update(cx, |this, cx| {
                    if let Some(Which::Folder(choice)) = &mut this.which {
                        choice.takes_along = on;
                        cx.notify();
                    }
                });
            });
        Dialog::new("download-folder", self.is_open)
            .title(files_downloads::choose_folder())
            .width(px(440.))
            .child(place)
            .child(div().mt(px(14.)).child(along))
            .button(
                Button::new("folder-no", common::cancel())
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            )
            .button(
                Button::new("folder-yes", files_downloads::choose_folder_use())
                    .variant(ButtonVariant::Primary)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close(cx);
                        let Some(Which::Folder(choice)) = &this.which else {
                            return;
                        };
                        let choice = choice.clone();
                        let files = if choice.takes_along {
                            choice.files
                        } else {
                            Vec::new()
                        };
                        download_folder::go(choice.folder, files, cx);
                    })),
            )
    }
}

impl Render for FileDialogs {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layer = div().absolute().children(self.matching.clone());
        let this = cx.entity();
        let close = move |_: &mut Window, cx: &mut App| this.update(cx, |this, cx| this.close(cx));
        match &self.which {
            None => layer,
            Some(Which::Removal(removal)) => {
                let removal = removal.clone();
                layer.child(self.removal(&removal, cx).on_close(close))
            }
            Some(Which::Facts(facts)) => {
                let facts = facts.clone();
                layer.child(self.facts(&facts, cx).on_close(close))
            }
            Some(Which::Folder(choice)) => {
                let choice = choice.clone();
                layer.child(self.folder(&choice, cx).on_close(close))
            }
        }
    }
}
