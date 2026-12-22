//! Dialogs that open from anywhere: putting songs into a playlist, making one,
//! doing away with one, and changing what one says about itself.

mod edit;

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyView, App, AppContext as _, ClickEvent, Context, Entity, Focusable as _, FontWeight, Global,
    IntoElement, ParentElement as _, Render, SharedString, Window, div, prelude::*, px,
};
use lapis_model::{Error, ErrorKind, Playlist, PlaylistId, PlaylistSummary, SongId};
use lapis_ui::format::thousands;
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, Checkbox, ConfirmDialog, Cover, Dialog, Icon, IconName,
    InputState, TextField, Toast, ToastTone, toast,
};

use self::edit::EditPlaylist;
use crate::account::{self, Act};
use crate::library::SongsChange;
use crate::pages::files;
use crate::route::Route;
use crate::services::services;
use crate::{artwork, navigator, words};

/// How long the name of a playlist may be.
const LONGEST_NAME: usize = 40;

type Saved = Rc<dyn Fn(PlaylistSummary, &mut App)>;

enum Which {
    Collect {
        songs: Vec<SongId>,
    },
    New {
        name: Entity<InputState>,
        private: bool,
        /// It was to be made without a name.
        is_nameless: bool,
        is_making: bool,
        /// Go into it as soon as it is there.
        songs: Vec<SongId>,
        /// It is made for them, and this is told of it.
        saving: Option<Saved>,
    },
    Question(Question),
}

/// Something to be sure about before it is done.
pub struct Question {
    pub title: SharedString,
    pub text: SharedString,
    pub yes: SharedString,
    /// Something is lost by it.
    pub is_danger: bool,
    pub then: Rc<dyn Fn(&mut App)>,
}

/// Draws whichever of them is open. What was in one stays there while it
/// closes.
pub struct Dialogs {
    which: Option<Which>,
    is_open: bool,
    edit: Option<Entity<EditPlaylist>>,
    /// One that a page keeps for itself.
    other: Option<AnyView>,
}

struct Installed(Entity<Dialogs>);

impl Global for Installed {}

fn dialogs(cx: &mut App) -> Entity<Dialogs> {
    if let Some(Installed(dialogs)) = cx.try_global() {
        return dialogs.clone();
    }
    let dialogs = cx.new(|cx| {
        // The playlists one can choose from.
        let library = services(cx).library.clone();
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        Dialogs {
            which: None,
            is_open: false,
            edit: None,
            other: None,
        }
    });
    cx.set_global(Installed(dialogs.clone()));
    dialogs
}

/// Goes over everything in the main window but the toasts.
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

/// Draws a dialog of somebody else, who knows whether it is open.
pub fn mount(dialog: impl Into<AnyView>, cx: &mut App) {
    let dialog = dialog.into();
    dialogs(cx).update(cx, |this, cx| {
        this.other = Some(dialog);
        cx.notify();
    });
}

/// Asks which playlist these songs are to go into.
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

/// Makes a playlist of these songs, called `title` unless the user says
/// otherwise. `saved` is told once they are in it.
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
                .placeholder("给歌单起个名字")
                .default_value(title)
        });
        // What is wrong with it is over once something is typed.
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

/// Asks before something is done that is not easily taken back.
pub fn ask(question: Question, cx: &mut App) {
    open(Which::Question(question), cx);
}

/// Asks before a playlist is deleted. If its page is open, one is led away.
pub fn delete_playlist(id: PlaylistId, title: Arc<str>, cx: &mut App) {
    let question = Question {
        title: format!("删除「{title}」？").into(),
        text: "歌单里的歌不会从别处消失，但这个歌单删掉后找不回来。".into(),
        yes: "删除".into(),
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
                let said = Toast::new(format!("已删除「{title}」"));
                toast(cx, said.icon(IconName::Trash));
                navigator::replace(Route::Playlist(id), Route::Home, cx);
            }
            Err(error) => {
                let failed = Toast::new("没能删除歌单").tone(ToastTone::Error);
                toast(cx, failed.description(words::trouble(&error)));
            }
        });
    })
    .detach();
}

/// Subscribes to a playlist or gives that up, and says so.
pub fn subscribe(playlist: PlaylistSummary, subscribed: bool, cx: &mut App) {
    subscribe_to("歌单", playlist, subscribed, cx);
}

/// The same for one that goes by another name.
pub fn subscribe_to(what: &str, playlist: PlaylistSummary, subscribed: bool, cx: &mut App) {
    set_subscribed(playlist.clone(), subscribed, cx);
    let said = if subscribed {
        Toast::new(format!("已收藏{what}")).icon(IconName::Check)
    } else {
        Toast::new("已取消收藏")
            .icon(IconName::HeartOff)
            .action("撤销", move |_, cx| {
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
                "没能收藏"
            } else {
                "没能取消收藏"
            };
            let failed = Toast::new(title).description(words::trouble(&error));
            cx.update(|cx| toast(cx, failed.tone(ToastTone::Error)));
        }
    })
    .detach();
}

/// Changes the name, the cover and the rest of a playlist of the user's.
pub fn edit_playlist(playlist: Playlist, cx: &mut App) {
    navigator::in_window(cx, move |window, cx| {
        let edit = cx.new(|cx| EditPlaylist::new(playlist, window, cx));
        reopen(edit, cx);
    });
}

/// Shows a dialog again that was closed with changes in it.
fn reopen(edit: Entity<EditPlaylist>, cx: &mut App) {
    edit.update(cx, |edit, cx| edit.show(cx));
    dialogs(cx).update(cx, |this, cx| {
        this.edit = Some(edit);
        cx.notify();
    });
}

/// How it went to put songs into a playlist.
pub enum Kept {
    Yes,
    /// They were in there before.
    Already,
    No(Error),
}

/// Puts songs into a playlist, and has `then` say how that went.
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

/// Puts songs into a playlist and says how that went.
fn put_into(playlist: &PlaylistSummary, songs: Vec<SongId>, cx: &mut App) {
    let (id, title) = (playlist.id, playlist.title.clone());
    keep(id, songs, cx, move |kept, cx| {
        let said = match kept {
            Kept::Yes => Toast::new(format!("已收藏到「{title}」")).icon(IconName::Check),
            Kept::Already => Toast::new(format!("已经在「{title}」里了")).icon(IconName::Check),
            Kept::No(error) => {
                let failed = Toast::new("没能收藏到歌单").tone(ToastTone::Error);
                return toast(cx, failed.description(words::trouble(&error)));
            }
        };
        let go = move |_: &mut Window, cx: &mut App| {
            navigator::go(Route::Playlist(id), cx);
        };
        toast(cx, said.action("查看", go));
    });
}

/// The same for a playlist that was made for them.
fn save_into(made: PlaylistSummary, songs: Vec<SongId>, saved: Saved, cx: &mut App) {
    let library = services(cx).library.clone();
    let change = SongsChange::Add(songs);
    let answer = library.update(cx, |library, cx| library.change_songs(made.id, change, cx));
    cx.spawn(async move |cx| {
        let answer = answer.await;
        cx.update(|cx| {
            if let Err(error) = answer {
                let failed = Toast::new("歌单建好了，歌没能放进去").tone(ToastTone::Error);
                return toast(cx, failed.description(words::trouble(&error)));
            }
            library.update(cx, |library, cx| library.tell_songs(made.id, cx));
            let id = made.id;
            let said = Toast::new(format!("已存成「{}」", made.title)).icon(IconName::Check);
            toast(
                cx,
                said.action("查看", move |_, cx| {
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
                    // What was typed is still there to be tried again.
                    if let Some(Which::New { is_making, .. }) = &mut this.which {
                        *is_making = false;
                    }
                    let failed = Toast::new("没能新建歌单").tone(ToastTone::Error);
                    toast(cx, failed.description(words::trouble(&error)));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The playlists to choose from, and the way to a new one.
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
                .rounded(radius)
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
        };
        let new = row("new".into())
            .child(plus)
            .child(div().font_weight(FontWeight::MEDIUM).child("新建歌单"))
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
                            .child(format!("{} 首", thousands(count))),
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
            .children(self.other.clone())
            .child(files::dialogs::layer(cx));
        let Some(which) = &self.which else {
            return layer;
        };
        match which {
            Which::Collect { songs } => {
                let title: SharedString = match songs.len() {
                    1 => "收藏到歌单".into(),
                    count => format!("把 {count} 首歌收藏到").into(),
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
                    Some(_) => ("存成歌单", format!("存下 {} 首", songs.len())),
                    None => ("新建歌单", "创建".to_owned()),
                };
                let error = is_nameless.then_some("歌单要有个名字");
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
                    .text_color(theme.text_tertiary)
                    .child("不勾就是公开的，公开后改不回来");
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
                                .child(part().child(label("名字")).child(field))
                                .child(
                                    part()
                                        .child(
                                            Checkbox::new("private", *private)
                                                .label("只有自己能看到")
                                                .on_change(move |chosen, window, cx| {
                                                    secret(&chosen, window, cx);
                                                }),
                                        )
                                        .child(hint),
                                ),
                        )
                        .button(Button::new("cancel", "取消").on_click({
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
                        // It may ask something else of this very layer.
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
