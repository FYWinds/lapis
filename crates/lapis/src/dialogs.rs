//! Dialogs that can be opened from anywhere: adding songs to a playlist, and
//! creating, editing and deleting playlists.

mod edit;

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyView, App, AppContext as _, ClickEvent, Context, Entity, Focusable as _, FontWeight, Global,
    IntoElement, ParentElement as _, Render, SharedString, Window, div, prelude::*, px,
};
use lapis_model::{Error, ErrorKind, Playlist, PlaylistId, PlaylistSummary, SongId};
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, Checkbox, ConfirmDialog, Cover, Dialog, Ground, Grounded,
    Icon, IconName, InputState, TextField, Toast, toast,
};

use self::edit::EditPlaylist;
use crate::data::artwork;
use crate::data::library::SongsChange;
use crate::messages::share::Share;
use crate::pages::files;
use crate::services::services;
use crate::shell::account::{self, Act};
use crate::shell::navigator;
use crate::shell::route::Route;
use crate::text::{common, dialogs};
use crate::things::versions::Versions;
use crate::words;

/// Maximum length of a playlist name, in characters.
const LONGEST_NAME: usize = 40;

type Saved = Rc<dyn Fn(PlaylistSummary, &mut App)>;

enum Which {
    Collect {
        songs: Vec<SongId>,
    },
    New {
        name: Entity<InputState>,
        private: bool,
        /// The user tried to create it without a name.
        is_nameless: bool,
        is_making: bool,
        /// Added to the playlist once it has been created.
        songs: Vec<SongId>,
        /// Called after `songs` have been saved to the new playlist. Set when
        /// the playlist is created to save them.
        saving: Option<Saved>,
    },
    Question(Question),
}

/// A confirmation dialog.
pub struct Question {
    pub title: SharedString,
    pub text: SharedString,
    pub yes: SharedString,
    /// Whether the user loses something by confirming.
    pub is_danger: bool,
    pub then: Rc<dyn Fn(&mut App)>,
}

/// Renders the open dialog. `which` is kept while the dialog closes, so that its
/// content stays visible during the animation.
pub struct Dialogs {
    which: Option<Which>,
    is_open: bool,
    edit: Option<Entity<EditPlaylist>>,
    share: Option<Entity<Share>>,
    versions: Option<Entity<Versions>>,
    /// A dialog owned by a page.
    other: Option<AnyView>,
}

struct Installed(Entity<Dialogs>);

impl Global for Installed {}

fn dialogs(cx: &mut App) -> Entity<Dialogs> {
    if let Some(Installed(dialogs)) = cx.try_global() {
        return dialogs.clone();
    }
    let dialogs = cx.new(|cx| {
        // The dialog lists the playlists from the library.
        let library = services(cx).library.clone();
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        Dialogs {
            which: None,
            is_open: false,
            edit: None,
            share: None,
            versions: None,
            other: None,
        }
    });
    cx.set_global(Installed(dialogs.clone()));
    dialogs
}

/// The layer above everything in the main window except the toasts.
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

/// Renders a dialog owned by another view, which controls whether it is open.
pub fn mount(dialog: impl Into<AnyView>, cx: &mut App) {
    let dialog = dialog.into();
    dialogs(cx).update(cx, |this, cx| {
        this.other = Some(dialog);
        cx.notify();
    });
}

/// Lets the user choose a playlist to add these songs to.
pub fn collect(songs: Vec<SongId>, cx: &mut App) {
    if !songs.is_empty() && account::locked(Act::Keep, cx).is_none() {
        open(Which::Collect { songs }, cx);
    }
}

pub fn new_playlist(cx: &mut App) {
    if account::locked(Act::Keep, cx).is_none() {
        make_one("", Vec::new(), None, cx);
    }
}

/// Opens the dialog to save these songs as a new playlist. `title` is the
/// suggested name. `saved` is called once the songs have been added.
pub fn save_as(
    title: &str,
    songs: Vec<SongId>,
    saved: impl Fn(PlaylistSummary, &mut App) + 'static,
    cx: &mut App,
) {
    if account::locked(Act::Keep, cx).is_none() {
        make_one(title, songs, Some(Rc::new(saved)), cx);
    }
}

fn make_one(title: &str, songs: Vec<SongId>, saving: Option<Saved>, cx: &mut App) {
    let title = title.to_owned();
    navigator::in_window(cx, move |window, cx| {
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(dialogs::name_hint())
                .default_value(title)
        });
        // Clear the error as soon as a name is typed.
        cx.observe(&name, |_, cx| {
            dialogs(cx).update(cx, |this, cx| {
                if let Some(Which::New {
                    name, is_nameless, ..
                }) = &mut this.which
                {
                    *is_nameless &= name.read(cx).value().trim().is_empty();
                    cx.notify();
                }
            });
        })
        .detach();
        open(
            Which::New {
                name,
                private: false,
                is_nameless: false,
                is_making: false,
                songs,
                saving,
            },
            cx,
        );
    });
}

/// Asks for confirmation before an action that is hard to undo.
pub fn ask(question: Question, cx: &mut App) {
    open(Which::Question(question), cx);
}

/// Deletes a playlist after confirmation. If its page is open, it is replaced by
/// the home page.
pub fn delete_playlist(id: PlaylistId, title: Arc<str>, cx: &mut App) {
    let question = Question {
        title: dialogs::delete_playlist(&title).into(),
        text: dialogs::delete_playlist_text().into(),
        yes: common::delete().into(),
        is_danger: true,
        then: Rc::new(move |cx| delete(id, title.clone(), cx)),
    };
    ask(question, cx);
}

fn delete(id: PlaylistId, title: Arc<str>, cx: &mut App) {
    let library = services(cx).library.clone();
    let answer = library.update(cx, |library, cx| library.delete_playlist(id, cx));
    cx.spawn(async move |cx| {
        let answer = answer.await;
        cx.update(|cx| match answer {
            Ok(()) => {
                let said = Toast::new(dialogs::playlist_deleted(title));
                toast(cx, said.icon(IconName::Trash));
                navigator::replace(Route::Playlist(id), Route::Home, cx);
            }
            Err(error) => {
                toast(cx, words::failed(dialogs::delete_failed(), &error));
            }
        });
    })
    .detach();
}

/// Subscribes to or unsubscribes from a playlist and shows a toast.
pub fn subscribe(playlist: PlaylistSummary, subscribed: bool, cx: &mut App) {
    subscribe_to(dialogs::subscribed(), playlist, subscribed, cx);
}

/// Like [`subscribe`], with `done` as the text of the toast.
pub fn subscribe_to(done: &'static str, playlist: PlaylistSummary, subscribed: bool, cx: &mut App) {
    set_subscribed(playlist.clone(), subscribed, cx);
    let said = if subscribed {
        Toast::new(done).icon(IconName::Check)
    } else {
        Toast::new(dialogs::unsubscribed())
            .icon(IconName::HeartOff)
            .action(common::undo(), move |_, cx| {
                set_subscribed(playlist.clone(), true, cx)
            })
    };
    toast(cx, said);
}

pub fn unsubscribe(id: PlaylistId, cx: &mut App) {
    let library = services(cx).library.read(cx);
    if let Some(playlist) = library.playlist(id).cloned() {
        subscribe(playlist, false, cx);
    }
}

fn set_subscribed(playlist: PlaylistSummary, subscribed: bool, cx: &mut App) {
    let library = services(cx).library.clone();
    let answer = library.update(cx, |library, cx| {
        library.set_subscribed(&playlist, subscribed, cx)
    });
    cx.spawn(async move |cx| {
        if let Err(error) = answer.await {
            let title = if subscribed {
                dialogs::subscribe_failed()
            } else {
                dialogs::unsubscribe_failed()
            };
            cx.update(|cx| toast(cx, words::failed(title, &error)));
        }
    })
    .detach();
}

/// Opens the dialog to edit one of the user's own playlists.
pub fn edit_playlist(playlist: Playlist, cx: &mut App) {
    navigator::in_window(cx, move |window, cx| {
        let edit = cx.new(|cx| EditPlaylist::new(playlist, window, cx));
        reopen(edit, cx);
    });
}

/// Shows an edit dialog again that was closed with unsaved changes.
fn reopen(edit: Entity<EditPlaylist>, cx: &mut App) {
    edit.update(cx, |edit, cx| edit.show(cx));
    dialogs(cx).update(cx, |this, cx| {
        this.edit = Some(edit);
        cx.notify();
    });
}

/// Shows the dialog that sends an item to other users.
pub fn show_share(share: Entity<Share>, cx: &mut App) {
    dialogs(cx).update(cx, |this, cx| {
        this.share = Some(share);
        cx.notify();
    });
}

/// Shows the dialog with other versions of a song, on top of the dialog of a
/// page.
pub fn show_versions(versions: Entity<Versions>, cx: &mut App) {
    dialogs(cx).update(cx, |this, cx| {
        this.versions = Some(versions);
        cx.notify();
    });
}

/// Removes the share dialog with everything in it. Call when the account changes.
pub fn drop_share(cx: &mut App) {
    dialogs(cx).update(cx, |this, cx| {
        this.share = None;
        cx.notify();
    });
}

/// The result of adding songs to a playlist.
pub enum Kept {
    Yes,
    /// The songs were already in the playlist.
    Already,
    No(Error),
}

/// Adds songs to a playlist and passes the result to `then`.
pub fn keep(
    playlist: PlaylistId,
    songs: Vec<SongId>,
    cx: &mut App,
    then: impl FnOnce(Kept, &mut App) + 'static,
) {
    let library = services(cx).library.clone();
    let change = SongsChange::Add(songs);
    let answer = library.update(cx, |library, cx| library.change_songs(playlist, change, cx));
    cx.spawn(async move |cx| {
        let answer = answer.await;
        cx.update(|cx| {
            let kept = match answer {
                Ok(()) => {
                    library.update(cx, |library, cx| library.tell_songs(playlist, cx));
                    Kept::Yes
                }
                Err(error) if error.kind == ErrorKind::Duplicate => Kept::Already,
                Err(error) => Kept::No(error),
            };
            then(kept, cx);
        });
    })
    .detach();
}

/// Adds songs to a playlist and shows the result in a toast.
fn put_into(playlist: &PlaylistSummary, songs: Vec<SongId>, cx: &mut App) {
    let (id, title) = (playlist.id, playlist.title.clone());
    keep(id, songs, cx, move |kept, cx| {
        let said = match kept {
            Kept::Yes => Toast::new(common::saved_to(title)).icon(IconName::Check),
            Kept::Already => Toast::new(common::saved_already(title)).icon(IconName::Check),
            Kept::No(error) => {
                return toast(cx, words::failed(dialogs::add_failed(), &error));
            }
        };
        let go = move |_: &mut Window, cx: &mut App| {
            navigator::go(Route::Playlist(id), cx);
        };
        toast(cx, said.action(common::see(), go));
    });
}

/// Adds songs to the playlist that was just created for them.
fn save_into(made: PlaylistSummary, songs: Vec<SongId>, saved: Saved, cx: &mut App) {
    let library = services(cx).library.clone();
    let change = SongsChange::Add(songs);
    let answer = library.update(cx, |library, cx| library.change_songs(made.id, change, cx));
    cx.spawn(async move |cx| {
        let answer = answer.await;
        cx.update(|cx| {
            if let Err(error) = answer {
                return toast(cx, words::failed(dialogs::kept_empty(), &error));
            }
            library.update(cx, |library, cx| library.tell_songs(made.id, cx));
            let id = made.id;
            let said = Toast::new(dialogs::kept_as(&made.title)).icon(IconName::Check);
            toast(
                cx,
                said.action(common::see(), move |_, cx| {
                    navigator::go(Route::Playlist(id), cx)
                }),
            );
            saved(made, cx);
        });
    })
    .detach();
}

impl Dialogs {
    fn close(&mut self, cx: &mut Context<Self>) {
        self.is_open = false;
        cx.notify();
    }

    fn collected(&mut self, playlist: &PlaylistSummary, cx: &mut Context<Self>) {
        if let Some(Which::Collect { songs }) = &self.which {
            let songs = songs.clone();
            self.close(cx);
            put_into(playlist, songs, cx);
        }
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Which::New {
            name,
            private,
            is_nameless,
            is_making,
            songs,
            saving,
        }) = &mut self.which
        else {
            return;
        };
        let title: Arc<str> = name.read(cx).value().trim().into();
        *is_nameless = title.is_empty();
        cx.notify();
        if title.is_empty() {
            return name.focus_handle(cx).focus(window, cx);
        }
        if std::mem::replace(is_making, true) {
            return;
        }
        let (private, songs, saving) = (*private, songs.clone(), saving.clone());
        let library = services(cx).library.clone();
        let answer = library.update(cx, |library, cx| {
            library.create_playlist(title, private, cx)
        });
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| match answer {
                Ok(made) => {
                    this.close(cx);
                    if let Some(saving) = saving {
                        save_into(made, songs, saving, cx);
                    } else if !songs.is_empty() {
                        put_into(&made, songs, cx);
                    }
                }
                Err(error) => {
                    // Keep the dialog open so that the user can try again.
                    if let Some(Which::New { is_making, .. }) = &mut this.which {
                        *is_making = false;
                    }
                    toast(cx, words::failed(dialogs::create_failed(), &error));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The list of playlists, with an entry to create a new one.
    fn choices(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let library = services(cx).library.clone();
        let playlists: Vec<_> = library.read(cx).own_playlists().cloned().collect();
        let theme = cx.theme();
        let (hover, radius) = (theme.hover, theme.radius_md);
        let small = theme.text_small;
        let (quiet, softer) = (theme.text_tertiary, theme.text_secondary);
        let plus = div()
            .flex_none()
            .size(px(40.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(theme.radius_sm)
            .bg(theme.ink(0.08))
            .child(Icon::new(IconName::Plus).size(px(18.)).color(softer));
        let row = move |id: gpui::ElementId| {
            div()
                .id(id)
                .h(px(54.))
                .flex_none()
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(12.))
                .ground(Ground::new(radius).hover(hover))
                .cursor_pointer()
        };
        let new = row("new".into())
            .child(plus)
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(common::new_playlist()),
            )
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                if let Some(Which::Collect { songs }) = &this.which {
                    make_one("", songs.clone(), None, cx);
                }
            }));
        let playlists: Vec<_> = playlists
            .into_iter()
            .map(|playlist| {
                let id = playlist.id;
                let cover = artwork::cover(&playlist.artwork, id.0, px(40.), window, cx);
                let count = playlist.song_count.unwrap_or(0) as usize;
                let words = div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(SharedString::from(playlist.title.clone())),
                    )
                    .child(
                        div()
                            .text_size(small)
                            .text_color(quiet)
                            .child(common::songs(count)),
                    );
                row(("playlist", id.0).into())
                    .child(Cover::new(cover, px(40.)))
                    .child(words)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.collected(&playlist, cx);
                    }))
            })
            .collect();
        div()
            .mx(px(-10.))
            .flex()
            .flex_col()
            .child(new)
            .children(playlists)
    }
}

impl Render for Dialogs {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_open = self.is_open;
        let this = cx.entity();
        let close = move |_: &mut Window, cx: &mut App| this.update(cx, |this, cx| this.close(cx));
        let layer = div()
            .absolute()
            .children(self.edit.clone())
            .children(self.share.clone())
            .children(self.other.clone())
            .children(self.versions.clone())
            .child(files::dialogs::layer(cx));
        let Some(which) = &self.which else {
            return layer;
        };
        match which {
            Which::Collect { songs } => {
                let title: SharedString = match songs.len() {
                    1 => common::save_to_playlist().into(),
                    count => dialogs::add_songs(count).into(),
                };
                layer.child(
                    Dialog::new("collect", is_open)
                        .title(title)
                        .width(px(400.))
                        .child(self.choices(window, cx))
                        .on_close(close),
                )
            }
            Which::New {
                name,
                private,
                is_nameless,
                is_making,
                saving,
                songs,
                ..
            } => {
                let (title, label_of_it) = match saving {
                    Some(_) => (common::keep_as_playlist(), dialogs::keep_songs(songs.len())),
                    None => (common::new_playlist(), dialogs::create().to_owned()),
                };
                let error = is_nameless.then(dialogs::name_needed);
                let field = TextField::new("name", name).max(LONGEST_NAME).error(error);
                let theme = cx.theme();
                let label = |text: &'static str| {
                    div()
                        .text_size(theme.text_small)
                        .text_color(theme.text_secondary)
                        .child(text)
                };
                let hint = div()
                    .text_size(theme.text_small)
                    .text_color(theme.text_secondary)
                    .child(dialogs::private_hint());
                let part = || div().flex().flex_col().gap(px(6.));
                let secret = cx.listener(|this, chosen: &bool, _, cx| {
                    if let Some(Which::New { private, .. }) = &mut this.which {
                        *private = *chosen;
                        cx.notify();
                    }
                });
                layer.child(
                    Dialog::new("new-playlist", is_open)
                        .title(title)
                        .begin_with(name, cx)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(16.))
                                .child(part().child(label(common::name())).child(field))
                                .child(
                                    part()
                                        .child(
                                            Checkbox::new("private", *private)
                                                .label(dialogs::private())
                                                .on_change(move |chosen, window, cx| {
                                                    secret(&chosen, window, cx);
                                                }),
                                        )
                                        .child(hint),
                                ),
                        )
                        .button(Button::new("cancel", common::cancel()).on_click({
                            let close = close.clone();
                            move |_, window, cx| close(window, cx)
                        }))
                        .button(
                            Button::new("create", label_of_it)
                                .variant(ButtonVariant::Primary)
                                .disabled(*is_making)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.create(window, cx);
                                })),
                        )
                        .on_close(close),
                )
            }
            Which::Question(question) => {
                let then = question.then.clone();
                layer.child(
                    ConfirmDialog::new("question", is_open)
                        .title(question.title.clone())
                        .description(question.text.clone())
                        .confirm_label(question.yes.clone())
                        .danger(question.is_danger)
                        // Deferred because `then` may open another question in this
                        // same view.
                        .on_confirm(move |_, cx| {
                            let then = then.clone();
                            cx.defer(move |cx| then(cx));
                        })
                        .on_close(close),
                )
            }
        }
    }
}
