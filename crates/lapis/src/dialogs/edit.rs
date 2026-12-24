//! The dialog for editing the details of the user's own playlist.

use std::sync::Arc;

use bytes::Bytes;
use gpui::{
    AppContext as _, Context, Entity, Focusable as _, IntoElement, Render, RenderImage,
    SharedString, Subscription, Task, Window, div, prelude::*, px,
};
use lapis_model::{Artwork, Playlist, PlaylistEdit, Song, TagGroup};
use lapis_store::CacheKey;
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, Checkbox, Chip, ConfirmDialog, Cover, CoverArt, Dialog,
    DropdownMenu, Icon, IconName, InputState, Menu, MenuItem, Popover, TextArea, TextField,
    TextareaState, Toast, ToastTone, Unveil, toast,
};

use super::reopen;
use crate::app::outside::{self, Wanted};
use crate::data::artwork;
use crate::data::asked::{Answered, Asked, DAY};
use crate::services::services;
use crate::text::{common, dialogs, dialogs_edit};
use crate::things::tag_picker::{PickedTags, PickerGroup, TagPicker};
use crate::words;

const LONGEST_NAME: usize = 60;
const LONGEST_DESCRIPTION: usize = 1000;
const MOST_TAGS: usize = 3;
/// The side of the cover in the dialog.
const COVER: f32 = 148.;

/// A new cover, encoded for the upload.
struct NewCover {
    file: Bytes,
    preview: Arc<RenderImage>,
}

/// Error messages for the parts that could not be saved.
#[derive(Default)]
struct Refused {
    words: Option<SharedString>,
    cover: Option<SharedString>,
    public: Option<SharedString>,
}

pub struct EditPlaylist {
    /// The playlist as saved by the service.
    playlist: Playlist,
    name: Entity<InputState>,
    description: Entity<TextareaState>,
    tags: Entity<TagPicker>,
    cover: Option<NewCover>,
    is_public: bool,
    /// Whether the confirmation for making it public is open.
    is_asking: bool,
    is_nameless: bool,
    is_open: bool,
    refused: Refused,
    work: Task<()>,
    is_saving: bool,
    /// The available tags.
    _groups: Entity<Asked<Vec<TagGroup>>>,
    _watching: [Subscription; 4],
}

impl EditPlaylist {
    pub fn new(playlist: Playlist, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let title = SharedString::from(playlist.summary.title.clone());
        let name = cx.new(|cx| InputState::new(window, cx).default_value(title));
        let text: SharedString = playlist.description.clone().unwrap_or_default().into();
        let description = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(dialogs_edit::description_hint())
                .default_value(text)
        });
        let tags = cx.new(|_| TagPicker::new(playlist.tags.to_vec(), MOST_TAGS));
        let groups =
            cx.new(|cx| Asked::lasting(DAY, CacheKey::playlist_tags, |it| it.playlist_tags(), cx));
        let watching = [
            cx.subscribe(&groups, |this: &mut Self, groups, _: &Answered, cx| {
                let asked = groups.read(cx);
                let Some(groups) = asked.value() else {
                    let error = asked.load().error();
                    return log::warn!("could not load the playlist tags: {error:?}");
                };
                let groups = groups.iter().map(|group| PickerGroup {
                    name: group.name.clone(),
                    tags: group.tags.iter().map(|tag| (tag.clone(), None)).collect(),
                });
                let groups = groups.collect();
                this.tags.update(cx, |it, cx| it.set_groups(groups, cx));
            }),
            cx.observe(&name, |this: &mut Self, name, cx| {
                this.is_nameless &= name.read(cx).value().trim().is_empty();
                cx.notify();
            }),
            cx.observe(&description, |_, _, cx| cx.notify()),
            cx.subscribe(&tags, |_, _, _: &PickedTags, cx| cx.notify()),
        ];
        Self {
            playlist,
            name,
            description,
            tags,
            cover: None,
            is_public: false,
            is_asking: false,
            is_nameless: false,
            is_open: false,
            refused: Refused::default(),
            work: Task::ready(()),
            is_saving: false,
            _groups: groups,
            _watching: watching,
        }
    }

    pub fn show(&mut self, cx: &mut Context<Self>) {
        self.is_open = true;
        cx.notify();
    }

    /// Only the changed fields among title, description and tags.
    fn edit(&self, cx: &Context<Self>) -> PlaylistEdit {
        let title: Arc<str> = self.name.read(cx).value().trim().into();
        let description: Arc<str> = self.description.read(cx).value().trim().into();
        let tags = self.tags.read(cx).picked();
        PlaylistEdit {
            title: (title != self.playlist.summary.title).then_some(title),
            description: (*description != *self.playlist.description.clone().unwrap_or_default())
                .then_some(description),
            tags: (*tags != *self.playlist.tags).then(|| tags.to_vec()),
        }
    }

    fn is_changed(&self, cx: &Context<Self>) -> bool {
        self.edit(cx) != PlaylistEdit::default() || self.cover.is_some() || self.is_public
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.is_saving {
            return;
        }
        self.is_open = false;
        cx.notify();
        if self.is_changed(cx) {
            let this = cx.entity();
            let kept = Toast::new(dialogs_edit::not_saved()).icon(IconName::Pencil);
            toast(
                cx,
                kept.action(dialogs_edit::not_saved_go_on(), move |_, cx| {
                    reopen(this.clone(), cx)
                }),
            );
        }
    }

    /// Sends the changed parts one after the other. Parts that were saved are
    /// not sent again when the user retries the rest.
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.is_nameless = self.name.read(cx).value().trim().is_empty();
        cx.notify();
        if self.is_nameless {
            return self.name.focus_handle(cx).focus(window, cx);
        }
        if self.is_saving {
            return;
        }
        self.is_saving = true;
        self.refused = Refused::default();
        let id = self.playlist.summary.id;
        let library = services(cx).library.clone();
        let edit = self.edit(cx);
        let cover = self.cover.as_ref().map(|cover| cover.file.clone());
        let is_public = self.is_public;
        self.work = cx.spawn(async move |this, cx| {
            if edit != PlaylistEdit::default() {
                let sent = edit.clone();
                let answer = library.update(cx, |library, cx| library.edit_playlist(id, sent, cx));
                let answer = answer.await;
                let _ = this.update(cx, |this, _| match answer {
                    Ok(()) => this.took(edit),
                    Err(error) => this.refused.words = Some(words::trouble(&error)),
                });
            }
            if let Some(cover) = cover {
                let answer = library.update(cx, |library, cx| library.set_cover(id, cover, cx));
                let answer = answer.await;
                let _ = this.update(cx, |this, _| match answer {
                    Ok(artwork) => {
                        this.playlist.summary.artwork = artwork;
                        this.cover = None;
                    }
                    Err(error) => this.refused.cover = Some(words::trouble(&error)),
                });
            }
            if is_public {
                let answer = library.update(cx, |library, cx| library.publish(id, cx));
                let answer = answer.await;
                let _ = this.update(cx, |this, _| match answer {
                    Ok(()) => {
                        this.playlist.summary.private = false;
                        this.is_public = false;
                    }
                    Err(error) => this.refused.public = Some(words::trouble(&error)),
                });
            }
            let _ = this.update(cx, |this, cx| this.saved(cx));
        });
    }

    fn took(&mut self, edit: PlaylistEdit) {
        let playlist = &mut self.playlist;
        if let Some(title) = edit.title {
            playlist.summary.title = title;
        }
        if let Some(description) = edit.description {
            playlist.description = (!description.is_empty()).then_some(description);
        }
        if let Some(tags) = edit.tags {
            playlist.tags = tags.into();
        }
    }

    fn saved(&mut self, cx: &mut Context<Self>) {
        self.is_saving = false;
        cx.notify();
        let library = services(cx).library.clone();
        let playlist = self.playlist.clone();
        library.update(cx, |library, cx| library.tell_edited(playlist, cx));
        let Refused {
            words,
            cover,
            public,
        } = &self.refused;
        if words.is_none() && cover.is_none() && public.is_none() {
            self.is_open = false;
            toast(
                cx,
                Toast::new(dialogs_edit::saved()).tone(ToastTone::Success),
            );
        }
    }

    /// Crops a picture to a square and uses it as the new cover.
    fn take_cover(
        &mut self,
        file: impl Future<Output = Option<Bytes>> + Send + 'static,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let drawn = window.box_length(px(COVER)).as_f32();
        let pixels = (drawn * window.scale_factor()).round() as u32;
        let made = cx.background_spawn(async move {
            let file = artwork::square_jpeg(&file.await?)?;
            let preview = artwork::picture(&file, pixels).await?;
            Some(NewCover { file, preview })
        });
        cx.spawn(async move |this, cx| {
            let made = made.await;
            let _ = this.update(cx, |this, cx| {
                match made {
                    Some(cover) => {
                        this.cover = Some(cover);
                        this.refused.cover = None;
                    }
                    None => this.refused.cover = Some(dialogs_edit::cover_unusable().into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn choose_file(&mut self, window: &Window, cx: &mut Context<Self>) {
        let chosen = outside::choose(Wanted::File, dialogs_edit::cover_choose(), cx);
        let scale = window.window_handle();
        cx.spawn(async move |this, cx| {
            let Some(path) = chosen.await.pop() else {
                return;
            };
            let _ = scale.update(cx, |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    let file = async move { std::fs::read(path).ok().map(Bytes::from) };
                    this.take_cover(file, window, cx);
                });
            });
        })
        .detach();
    }

    /// The first song in the playlist that has a cover.
    fn first_song(&self, cx: &Context<Self>) -> Option<Arc<Song>> {
        let songs = services(cx).songs.read(cx);
        (self.playlist.entries.iter())
            .filter_map(|entry| songs.song(entry.song))
            .find(|song| song.album.artwork != Artwork::None)
            .cloned()
    }

    fn cover(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let summary = &self.playlist.summary;
        let art = match &self.cover {
            Some(cover) => CoverArt::Picture {
                image: cover.preview.clone(),
                of: 0,
            },
            None => artwork::cover(&summary.artwork, summary.id.0, px(COVER), window, cx),
        };
        let theme = cx.theme();
        let radius = theme.radius_lg;
        let over = div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(6.))
            .rounded(radius)
            .bg(gpui::black().opacity(0.5))
            .text_size(theme.text_small)
            .text_color(gpui::white())
            .child(
                Icon::new(IconName::Image)
                    .size(px(16.))
                    .color(gpui::white()),
            )
            .child(dialogs_edit::cover());
        let first = self.first_song(cx);
        let this = cx.entity();
        let menu = move |_: &mut Window, _: &mut gpui::App| {
            let (choose, take, first) = (this.clone(), this.clone(), first.clone());
            Menu::new()
                .item(
                    MenuItem::new(dialogs_edit::cover_from_computer())
                        .icon(IconName::ImagePlus)
                        .on_select(move |window, cx| {
                            choose.update(cx, |this, cx| this.choose_file(window, cx));
                        }),
                )
                .item(
                    MenuItem::new(dialogs_edit::cover_from_song())
                        .icon(IconName::Music)
                        .disabled(first.is_none())
                        .on_select(move |window, cx| {
                            let Some(song) = &first else {
                                return;
                            };
                            let file = artwork::file(&song.album.artwork, 800, cx);
                            let file = async move { file.await.ok() };
                            take.update(cx, |this, cx| this.take_cover(file, window, cx));
                        }),
                )
        };
        let button = Unveil::new("cover", over)
            .radius(radius)
            .child(Cover::new(art, px(COVER)).radius(radius));
        div()
            .flex_none()
            .w(px(COVER))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(DropdownMenu::new("cover-menu", button, menu))
            .children(self.refused.cover.clone().map(|why| {
                div()
                    .text_size(cx.theme().text_small)
                    .text_color(cx.theme().danger)
                    .child(why)
            }))
    }
}

impl Render for EditPlaylist {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cover = self.cover(window, cx);
        let theme = cx.theme();
        let (small, softer, danger) = (theme.text_small, theme.text_secondary, theme.danger);
        let label = |text: &'static str| div().text_size(small).text_color(softer).child(text);
        let part = || div().flex().flex_col().gap(px(6.));
        let name_error = if self.is_nameless {
            Some(dialogs::name_needed().into())
        } else {
            self.refused.words.clone()
        };
        let chosen: Vec<_> = (self.tags.read(cx).picked().iter())
            .map(|tag| {
                let name = SharedString::from(tag.clone());
                let (tags, tag) = (self.tags.clone(), tag.clone());
                Chip::new(name.clone(), name)
                    .chosen(true)
                    .removable()
                    .on_click(move |_, _, cx| tags.update(cx, |tags, cx| tags.toggle(&tag, cx)))
            })
            .collect();
        let tags = self.tags.clone();
        let add = Popover::new(
            "choose-tags",
            Chip::new("add-tag", dialogs_edit::tags_add()).icon(IconName::Plus),
            move |_, _, _| tags.clone(),
        );
        let public = self.playlist.summary.private.then(|| {
            let this = cx.entity();
            part()
                .child(
                    Checkbox::new("public", self.is_public)
                        .label(dialogs_edit::publish())
                        .on_change(move |chosen, _, cx| {
                            this.update(cx, |this, cx| {
                                // This can't be undone, so ask first.
                                if chosen {
                                    this.is_asking = true;
                                } else {
                                    this.is_public = false;
                                }
                                cx.notify();
                            });
                        }),
                )
                .children(
                    (self.refused.public.clone())
                        .map(|why| div().text_size(small).text_color(danger).child(why)),
                )
        });
        let form = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(
                part().child(label(common::name())).child(
                    TextField::new("name", &self.name)
                        .max(LONGEST_NAME)
                        .error(name_error),
                ),
            )
            .child(
                part().child(label(dialogs_edit::tags())).child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(8.))
                        .children(chosen)
                        .child(add),
                ),
            )
            .children(public);
        let body = div()
            .flex()
            .flex_col()
            .gap(px(18.))
            .child(div().flex().gap(px(22.)).child(cover).child(form))
            .child(
                part().child(label(dialogs_edit::description())).child(
                    TextArea::new("description", &self.description)
                        .rows(4)
                        .max(LONGEST_DESCRIPTION),
                ),
            );
        let (close, asked, dropped) = (cx.entity(), cx.entity(), cx.entity());
        let is_too_long = self.description.read(cx).value().chars().count() > LONGEST_DESCRIPTION;
        div()
            .child(
                Dialog::new("edit-playlist", self.is_open)
                    .title(common::edit_playlist())
                    .width(px(560.))
                    .begin_with(&self.name, cx)
                    .child(body)
                    .button(
                        Button::new("cancel", common::cancel())
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    )
                    .button(
                        Button::new(
                            "save",
                            if self.is_saving {
                                dialogs_edit::saving()
                            } else {
                                dialogs_edit::save()
                            },
                        )
                        .variant(ButtonVariant::Primary)
                        .disabled(self.is_saving || is_too_long)
                        .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    )
                    .on_close(move |_, cx| close.update(cx, |this, cx| this.close(cx))),
            )
            .child(
                ConfirmDialog::new("publish", self.is_asking)
                    .title(dialogs_edit::publish_ask())
                    .description(dialogs_edit::publish_text())
                    .confirm_label(dialogs_edit::publish_yes())
                    .on_confirm(move |_, cx| {
                        asked.update(cx, |this, cx| {
                            (this.is_public, this.is_asking) = (true, false);
                            cx.notify();
                        });
                    })
                    .on_close(move |_, cx| {
                        dropped.update(cx, |this, cx| {
                            this.is_asking = false;
                            cx.notify();
                        });
                    }),
            )
    }
}
