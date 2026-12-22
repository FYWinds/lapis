use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, ClipboardItem, Context, Entity, IntoElement, Render, Task, Window, prelude::*, px,
};
use lapis_model::{Load, Origin, Phase, Playlist, PlaylistId, PlaylistKind, SongId};
use lapis_ui::format::{self, Calendar};
use lapis_ui::{
    Button, ButtonVariant, ComponentMeta, ComponentUse, DropdownMenu, IconButton, IconName, Menu,
    MenuItem, Message, PageFrame, PageHeader, PageScroll, Tabs, Toast, ToastTone, TrackRow,
    TrackTable, component_meta, toast,
};

use crate::artwork;
use crate::navigator::{HEADLINE_COVER, Headline, Page};
use crate::playback::{self, Turned};
use crate::services::services;
use crate::song_list::SongList;

static META: ComponentMeta = component_meta!("PlaylistPage");

/// Adding up the lengths of more songs than this would mean asking for them.
const SUMMED: usize = 1_000;
/// Rows drawn while nothing is known.
const PENDING: usize = 12;

/// A playlist: what it is, then its songs.
pub struct PlaylistPage {
    id: PlaylistId,
    playlist: Load<Playlist>,
    songs: Option<Entity<SongList>>,
    scroll: PageScroll,
    asking: Task<()>,
}

impl PlaylistPage {
    pub fn new(id: PlaylistId, cx: &mut Context<Self>) -> Self {
        // The buttons say whether this playlist is the one that plays.
        let playback = services(cx).playback.clone();
        cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify())
            .detach();
        let mut this = Self {
            id,
            playlist: Load::default(),
            songs: None,
            scroll: PageScroll::new(),
            asking: Task::ready(()),
        };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.playlist.begin();
        cx.notify();
        let answer = services(cx).backend().playlist(self.id);
        self.asking = cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| this.loaded(answer, cx));
        });
    }

    fn loaded(&mut self, answer: lapis_model::Result<Playlist>, cx: &mut Context<Self>) {
        let answer = answer.map(|mut playlist| {
            let (source, scroll) = (playback::source(&playlist.summary), self.scroll.clone());
            let entries = playlist.entries.clone();
            let known = std::mem::take(&mut playlist.songs);
            let songs = services(cx).songs.clone();
            songs.update(cx, |songs, cx| songs.add(known, cx));
            self.songs = Some(cx.new(|cx| SongList::new(entries, source, scroll, cx)));
            playlist
        });
        self.playlist.finish(answer);
        cx.notify();
    }

    fn is_playing(&self, cx: &App) -> bool {
        let playback = services(cx).playback.read(cx);
        playback.is_from(Origin::Playlist(self.id)) && playback.is_playing()
    }

    /// The length of all songs together, if all are known.
    fn length(&self, playlist: &Playlist, cx: &App) -> Option<Duration> {
        if playlist.entries.is_empty() || playlist.entries.len() > SUMMED {
            return None;
        }
        let songs = services(cx).songs.read(cx);
        let length = |id: SongId| songs.song(id).map(|song| song.duration);
        playlist
            .entries
            .iter()
            .map(|entry| length(entry.song))
            .sum()
    }

    fn header(
        &self,
        playlist: &Playlist,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let summary = &playlist.summary;
        let empty = playlist.entries.is_empty();
        let cover = artwork::cover(
            &summary.artwork,
            summary.id.0,
            PageHeader::cover_size(window),
            window,
            cx,
        );
        let mut header = PageHeader::new("header", &self.scroll, summary.title.clone())
            .cover(cover)
            .kind(if summary.private {
                "歌单 · 只有自己能看到"
            } else {
                "歌单"
            })
            .introduction(playlist.description.clone())
            .fact(format!("{} 首", format::thousands(playlist.entries.len())));
        if let Some(owner) = &summary.owner {
            header = header.owner(owner.name.clone(), None);
        }
        // It was made together with the account, which says nothing.
        if summary.kind != PlaylistKind::Liked {
            let day = Calendar::now().date(playlist.created_at);
            header = header.made(format!("{day} 创建"));
        }
        if let Some(length) = self.length(playlist, cx) {
            header = header.fact(format::length(length));
        }
        if summary.play_count > 0 {
            header = header.fact(format!("播放 {} 次", format::count(summary.play_count)));
        }

        let playing = self.is_playing(cx);
        let (label, icon) = if playing {
            ("暂停", IconName::PauseFilled)
        } else {
            ("播放全部", IconName::PlayFilled)
        };
        let title = summary.title.clone();
        header
            .action(
                Button::new("play-all", label)
                    .icon(icon)
                    .variant(ButtonVariant::Primary)
                    .disabled(empty)
                    .on_click(cx.listener(|this, _, _, cx| this.play(cx))),
            )
            .action(
                Button::new("shuffle-all", "随机播放")
                    .icon(IconName::Shuffle)
                    .disabled(empty)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(songs) = this.songs.clone() {
                            songs.update(cx, |songs, cx| songs.play_shuffled(cx));
                        }
                    })),
            )
            .action(DropdownMenu::new(
                "more",
                IconButton::new("more-button", IconName::Ellipsis).tooltip("更多"),
                move |_, _| {
                    let title = title.clone();
                    Menu::new().item(MenuItem::new("复制歌单名").icon(IconName::Copy).on_select(
                        move |_, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(title.to_string()));
                            toast(cx, Toast::new("已复制").tone(ToastTone::Success));
                        },
                    ))
                },
            ))
    }

    fn play(&mut self, cx: &mut Context<Self>) {
        if let Some(songs) = self.songs.clone() {
            songs.update(cx, |songs, cx| songs.play_all(cx));
        }
    }

    fn nothing(kind: PlaylistKind) -> Message {
        let (icon, title, text) = match kind {
            PlaylistKind::Liked => (
                IconName::Heart,
                "还没有喜欢的歌",
                "点歌曲旁边的心，就会收在这里",
            ),
            PlaylistKind::Own => (IconName::ListMusic, "歌单还是空的", "还没有放歌进来"),
            PlaylistKind::Subscribed | PlaylistKind::Other => {
                (IconName::ListMusic, "歌单还是空的", "创建者还没有放歌进来")
            }
        };
        Message::new(icon, title).text(text)
    }
}

impl Page for PlaylistPage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn headline(this: &Entity<Self>, window: &mut Window, cx: &mut App) -> Option<Headline> {
        let summary = this.read(cx).playlist.value()?.summary.clone();
        let cover = artwork::cover(
            &summary.artwork,
            summary.id.0,
            px(HEADLINE_COVER),
            window,
            cx,
        );
        let page = this.clone();
        Some(Headline {
            title: summary.title.into(),
            cover,
            playing: this.read(cx).is_playing(cx),
            play: Some(Rc::new(move |_, cx| {
                page.update(cx, |page, cx| page.play(cx));
            })),
        })
    }
}

impl Render for PlaylistPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = PageFrame::new(("playlist", self.id.0), &self.scroll);
        let page = match (self.playlist.value(), self.playlist.phase()) {
            (Some(playlist), _) => {
                let tint = artwork::palette(&playlist.summary.artwork, playlist.summary.id.0, cx)
                    .map(|palette| palette.vibrant);
                let frame = frame.tint(tint).child(self.header(playlist, window, cx));
                match &self.songs {
                    Some(songs) if !playlist.entries.is_empty() => frame
                        .guide(songs.read(cx).guide(cx))
                        .child(
                            section().child(
                                Tabs::new("tabs", 0)
                                    .items(["歌曲"])
                                    .count(0, format::thousands(playlist.entries.len()))
                                    .divider(true),
                            ),
                        )
                        .child(songs.clone()),
                    _ => frame.child(Self::nothing(playlist.summary.kind)),
                }
            }
            (None, Phase::Failed(error)) => {
                let this = cx.entity().downgrade();
                frame.child(super::failure(error, move |_, cx| {
                    let _ = this.update(cx, |this, cx| this.load(cx));
                }))
            }
            (None, _) => frame
                .child(PageHeader::loading(window))
                .child(section().child(Tabs::new("tabs", 0).items(["歌曲"]).divider(true)))
                .child(TrackTable::new(
                    "pending",
                    PENDING,
                    &self.scroll,
                    |index, _, _| TrackRow::loading(index, index),
                )),
        };
        ComponentUse::new(&META).tag(page)
    }
}

fn section() -> gpui::Div {
    gpui::div().px(px(lapis_ui::metrics::GUTTER))
}
