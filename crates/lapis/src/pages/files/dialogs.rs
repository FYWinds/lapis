//! Dialogs for files: removing, file information, download folders, upgrades,
//! and matching a file to a song.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyView, App, AppContext as _, Context, Entity, Global, IntoElement, Render, SharedString,
    Task, Window, div, prelude::*, px, relative,
};
use gpui_base::SelectableText;
use lapis_files::{LocalSong, OfficialFolder};
use lapis_model::{Error, Quality, SongId};
use lapis_ui::format::size;
use lapis_ui::{ActiveTheme, Button, ButtonVariant, Checkbox, Dialog, Icon, IconName, ProgressBar};

use super::download_folder::{self, Choice};
use super::matching::Matching;
use super::tagging::{self, Report, State as Tagging};
use super::upgrade::{self, Plan};
use super::{official, shown};
use crate::app::outside::reveal;
use crate::playing::now::quality_name;
use crate::services::services;
use crate::settings;
use crate::shell::navigator;
use crate::text::{
    common, files, files_downloads, files_official, files_tags as tags_text,
    files_upgrade as upgrade_text,
};
use crate::words;

type Then = Rc<dyn Fn(bool, &mut App)>;

/// Removing items from a list, optionally together with their files.
#[derive(Clone)]
pub struct Removal {
    pub title: String,
    /// The total size of the existing files. If zero, the dialog does not offer
    /// to delete them.
    pub bytes: u64,
    /// Whether to delete the files too.
    pub files: bool,
    /// What happens to the files if they are kept, and if they are deleted.
    pub keep: SharedString,
    pub drop: SharedString,
    pub ok: &'static str,
    pub then: Then,
}

/// Information about a file.
#[derive(Clone)]
pub struct Facts {
    pub rows: Vec<(&'static str, SharedString)>,
    /// The location of the file, if it exists.
    pub path: Option<PathBuf>,
}

enum Which {
    Removal(Removal),
    Facts(Facts),
    Folder(Choice),
    Upgrade(Upgrading),
    /// Adding missing tags. Its state is in [`tagging`].
    Tags,
    /// Whether to continue in the download folder of the official client.
    Official(OfficialFolder),
}

/// Progress of the search for better files.
#[derive(Clone)]
enum Upgrading {
    Looks { done: usize, all: usize },
    Found(Plan),
    Failed(Error),
}

struct FileDialogs {
    which: Option<Which>,
    is_open: bool,
    looking: Task<()>,
    matching: Option<Entity<Matching>>,
}

struct Installed(Entity<FileDialogs>);

impl Global for Installed {}

fn dialogs(cx: &mut App) -> Entity<FileDialogs> {
    if let Some(Installed(dialogs)) = cx.try_global() {
        return dialogs.clone();
    }
    let tagging = tagging::tagging(cx);
    let dialogs = cx.new(|cx| {
        cx.observe(&tagging, |_, _, cx| cx.notify()).detach();
        FileDialogs {
            which: None,
            is_open: false,
            looking: Task::ready(()),
            matching: None,
        }
    });
    cx.set_global(Installed(dialogs.clone()));
    dialogs
}

/// Returns the view of these dialogs. It is drawn with the other dialogs.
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

/// Asks whether to move the existing files to the new download folder.
pub fn take_along(choice: Choice, cx: &mut App) {
    open(Which::Folder(choice), cx);
}

/// Looks for better versions of these files and asks whether to download them.
pub fn upgrade(files: Vec<(SongId, Quality)>, cx: &mut App) {
    let all = files.len();
    open(Which::Upgrade(Upgrading::Looks { done: 0, all }), cx);
    let dialogs = dialogs(cx);
    let set = move |to: Upgrading, cx: &mut App| {
        dialogs.update(cx, |this, cx| {
            this.which = Some(Which::Upgrade(to));
            cx.notify();
        });
    };
    let looking = cx.spawn(async move |cx| {
        let tell = |done, cx: &mut App| set(Upgrading::Looks { done, all }, cx);
        let found = upgrade::look(files, tell, cx).await;
        cx.update(|cx| {
            let found = found.map_or_else(Upgrading::Failed, Upgrading::Found);
            set(found, cx);
        });
    });
    self::dialogs(cx).update(cx, |this, _| this.looking = looking);
}

/// Shows the state of adding missing tags.
pub fn tag(cx: &mut App) {
    open(Which::Tags, cx);
}

/// Whether the dialog of [`tag`] is open.
pub fn is_tagging(cx: &mut App) -> bool {
    let dialogs = dialogs(cx).read(cx);
    dialogs.is_open && matches!(dialogs.which, Some(Which::Tags))
}

/// Asks whether to use the download folder of the official client.
pub fn ask_for_official(folder: OfficialFolder, cx: &mut App) {
    open(Which::Official(folder), cx);
}

/// Asks which catalog song a file is.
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
        self.looking = Task::ready(());
        if let Some(Which::Official(_)) = self.which {
            official::was_asked(cx);
        }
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
                        // `then` may open another dialog in this entity, which
                        // is still being updated.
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

    fn upgrading(&self, state: &Upgrading, cx: &mut Context<Self>) -> Dialog {
        let dialog = Dialog::new("upgrade-all", self.is_open)
            .title(upgrade_text::title())
            .width(px(440.));
        let settings = settings::now(cx);
        let quality = quality_name(settings.downloads.quality);
        let theme = cx.theme();
        let about = |text: SharedString| {
            div()
                .text_size(theme.text_small)
                .text_color(theme.text_secondary)
                .line_height(relative(1.6))
                .child(text)
        };
        let leave = |label: &'static str| {
            Button::new("upgrade-no", label).on_click(cx.listener(|this, _, _, cx| this.close(cx)))
        };
        match state {
            Upgrading::Looks { done, all } => {
                let part = *done as f32 / (*all).max(1) as f32;
                dialog
                    .child(upgrade_text::looking(done, all))
                    .child(ProgressBar::new("upgrade-looks", part))
                    .button(leave(common::cancel()))
            }
            Upgrading::Failed(error) => dialog
                .child(upgrade_text::failed())
                .child(about(words::trouble(error)))
                .button(leave(common::close())),
            Upgrading::Found(plan) if plan.songs.is_empty() => dialog
                .child(upgrade_text::nothing())
                .child(about(upgrade_text::nothing_text(quality).into()))
                .button(leave(common::close())),
            Upgrading::Found(plan) => {
                let folder = shown(&services(cx).engine.download_folder());
                let count = plan.songs.len();
                dialog
                    .child(upgrade_text::found(count, size(plan.bytes)))
                    .child(about(upgrade_text::found_text(quality, folder).into()))
                    .button(leave(common::cancel()))
                    .button(
                        Button::new("upgrade-yes", upgrade_text::found_start())
                            .variant(ButtonVariant::Primary)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close(cx);
                                if let Some(Which::Upgrade(Upgrading::Found(plan))) = &this.which {
                                    upgrade::begin(plan.clone(), None, cx);
                                }
                            })),
                    )
            }
        }
    }

    fn tagging(&self, cx: &mut Context<Self>) -> Dialog {
        let tagging = tagging::tagging(cx);
        let state = tagging.read(cx).state().clone();
        let theme = cx.theme();
        let about = |text: SharedString| {
            div()
                .text_size(theme.text_small)
                .text_color(theme.text_secondary)
                .line_height(relative(1.6))
                .child(text)
        };
        let leave = |label: &'static str| {
            Button::new("tags-no", label).on_click(cx.listener(|this, _, _, cx| this.close(cx)))
        };
        let dialog = Dialog::new("add-tags", self.is_open)
            .title(tags_text::title())
            .width(px(460.));
        match state {
            Tagging::Asks(files) => dialog
                .child(tags_text::ask(files.len()))
                .child(about(tags_text::ask_text().into()))
                .child(about(tags_text::ask_left_out().into()))
                .button(leave(common::cancel()))
                .button(
                    Button::new("tags-yes", tags_text::ask_start())
                        .variant(ButtonVariant::Primary)
                        .on_click(move |_, _, cx| tagging.update(cx, |it, cx| it.start(cx))),
                ),
            Tagging::Runs {
                done,
                all,
                is_stopping,
            } => {
                let part = done as f32 / all.max(1) as f32;
                let stop = if is_stopping {
                    tags_text::running_stopping()
                } else {
                    tags_text::running_stop()
                };
                dialog
                    .child(tags_text::running(done, all))
                    .child(ProgressBar::new("tags-done", part).quiet(is_stopping))
                    .child(about(tags_text::running_text().into()))
                    .button(
                        Button::new("tags-stop", stop)
                            .disabled(is_stopping)
                            .on_click(move |_, _, cx| tagging.update(cx, |it, cx| it.stop(cx))),
                    )
                    .button(leave(tags_text::running_hide()))
            }
            Tagging::Done(report) => {
                let Report {
                    complete,
                    failed,
                    left,
                    trouble,
                    ..
                } = &report;
                let rest = [
                    (*complete > 0 && report.changed > 0)
                        .then(|| tags_text::done_complete(complete)),
                    (*left > 0).then(|| tags_text::done_left(left)),
                ];
                let rest = rest.into_iter().flatten().map(|text| about(text.into()));
                let trouble = trouble.clone();
                let trouble = trouble.map(|why| about(why).text_color(theme.danger));
                dialog
                    .child(tagging::headline(&report))
                    .children(rest)
                    .children(trouble)
                    .children((!failed.is_empty()).then(|| failures(failed, cx)))
                    .button(leave(common::close()))
            }
        }
    }

    fn official(&self, folder: &OfficialFolder, cx: &mut Context<Self>) -> Dialog {
        Dialog::new("official-folder", self.is_open)
            .title(files_official::ask())
            .width(px(440.))
            .child(place_of(&folder.path, cx))
            .child(
                div()
                    .line_height(relative(1.6))
                    .child(files_official::ask_text(folder.songs)),
            )
            .button(
                Button::new("official-no", files_official::ask_leave())
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            )
            .button(
                Button::new("official-yes", files_official::ask_use())
                    .variant(ButtonVariant::Primary)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close(cx);
                        if let Some(Which::Official(folder)) = &this.which {
                            let folder = folder.path.clone();
                            // This may open another dialog in this entity,
                            // which is still being updated.
                            cx.defer(move |cx| official::start_using(folder, cx));
                        }
                    })),
            )
    }

    fn folder(&self, choice: &Choice, cx: &mut Context<Self>) -> Dialog {
        let place = place_of(&choice.folder, cx);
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

/// The files that lack tags, and why.
fn failures(failed: &[(SharedString, SharedString)], cx: &App) -> gpui::Div {
    /// The number of files listed by name.
    const NAMED: usize = 20;
    let theme = cx.theme();
    let rows = failed.iter().take(NAMED).map(|(title, why)| {
        div()
            .flex()
            .gap(px(8.))
            .child(
                div()
                    .flex_none()
                    .max_w(px(190.))
                    .truncate()
                    .child(title.clone()),
            )
            .child(div().min_w_0().text_color(theme.danger).child(why.clone()))
    });
    let more = failed.len().saturating_sub(NAMED);
    div()
        .mt(px(4.))
        .px(px(12.))
        .py(px(10.))
        .flex()
        .flex_col()
        .gap(px(6.))
        .rounded(theme.radius_md)
        .bg(theme.ink(0.05))
        .text_size(theme.text_small)
        .text_color(theme.text_secondary)
        .child(tags_text::done_failed(failed.len()))
        .children(rows)
        .children((more > 0).then(|| tags_text::done_more_failed(more)))
}

/// Shows the path of the folder the dialog is about.
fn place_of(folder: &Path, cx: &App) -> gpui::Div {
    let theme = cx.theme();
    let icon = Icon::new(IconName::Folder)
        .size(px(16.))
        .color(theme.text_secondary);
    div()
        .px(px(12.))
        .py(px(10.))
        .flex()
        .items_center()
        .gap(px(10.))
        .rounded(theme.radius_md)
        .bg(theme.ink(0.05))
        .child(icon)
        .child(div().min_w_0().child(shown(folder)))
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
            Some(Which::Upgrade(state)) => {
                let state = state.clone();
                layer.child(self.upgrading(&state, cx).on_close(close))
            }
            Some(Which::Tags) => layer.child(self.tagging(cx).on_close(close)),
            Some(Which::Official(folder)) => {
                let folder = folder.clone();
                layer.child(self.official(&folder, cx).on_close(close))
            }
        }
    }
}
