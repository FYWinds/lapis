//! One album, artist or folder of the music on this machine: only what is here
//! of it, with the way to the whole in the catalogue.

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, Render, SharedString, Task, Window, div,
    prelude::*, px,
};
use lapis_model::{Origin, Playability};
use lapis_ui::format::{length, size, thousands};
use lapis_ui::{
    Button, ButtonVariant, ComponentMeta, ComponentUse, CoverArt, IconButton, IconName, Message,
    PageFrame, PageHeader, PageScroll, TrackColumn, component_meta,
};

use super::groups::{self, Opened, opened, page_of};
use super::local::{pending, spec};
use super::shelf::{Renewed, Shelf, shelf};
use super::shown;
use crate::navigator::{self, HEADLINE_COVER, Headline, Page};
use crate::outside::open_folder;
use crate::playback::Turned;
use crate::route::{LocalPart, Route};
use crate::services::services;
use crate::song_list::{Entry, SongList};
use crate::{artwork, network};

static META: ComponentMeta = component_meta!("LocalPartPage");

pub struct PartPage {
    part: LocalPart,
    opened: Option<Opened>,
    list: Option<Entity<SongList>>,
    /// How many songs the album has in the catalogue.
    whole: Option<usize>,
    asking: Task<()>,
    shows_playing: bool,
    scroll: PageScroll,
}

impl PartPage {
    pub fn new(part: LocalPart, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let shelf = shelf(cx);
        cx.subscribe(&shelf, Self::renewed).detach();
        let playback = services(cx).playback.clone();
        cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify())
            .detach();
        let mut this = Self {
            part,
            opened: opened(part, cx),
            list: None,
            whole: None,
            asking: Task::ready(()),
            shows_playing: false,
            scroll: PageScroll::new(),
        };
        this.show(false, cx);
        this
    }

    fn renewed(&mut self, _: Entity<Shelf>, event: &Renewed, cx: &mut Context<Self>) {
        if let Renewed::Songs(scanning) = event {
            self.opened = opened(self.part, cx);
            self.show(!scanning, cx);
            cx.notify();
        }
    }

    fn entries(&self, cx: &mut Context<Self>) -> Option<std::sync::Arc<[Entry]>> {
        let songs = self.opened.as_ref()?.songs.clone();
        let entries = shelf(cx).read(cx).entries_of(&songs);
        if !matches!(self.part, LocalPart::Album(_)) {
            return Some(entries);
        }
        // Their places on the album, where the files say so.
        let numbered = entries.iter().zip(songs.iter()).map(|(entry, song)| Entry {
            number: Some(song.tags.number).filter(|number| *number > 0),
            ..entry.clone()
        });
        Some(numbered.collect())
    }

    fn show(&mut self, sliding: bool, cx: &mut Context<Self>) {
        let Some(entries) = self.entries(cx) else {
            return;
        };
        if let Some(list) = &self.list {
            return list.update(cx, |list, cx| list.renew(entries, sliding, cx));
        }
        let title = self.title();
        let mut spec = spec(groups::source(title.to_string()));
        if matches!(self.part, LocalPart::Album(_)) {
            spec.dense = true;
            spec.columns = Rc::new(|width, _| {
                use TrackColumn::*;
                let mut columns = vec![Index, Title, Artists, Like];
                if width >= px(960.) {
                    columns.push(Added);
                }
                if width >= px(720.) {
                    columns.push(Size);
                }
                columns.extend([Format, Duration]);
                columns
            });
        }
        let list = cx.new(|cx| SongList::new(entries, spec, self.scroll.clone(), cx));
        cx.observe(&list, |_, _, cx| cx.notify()).detach();
        if self.shows_playing {
            list.read(cx).show_playing(cx);
        }
        self.list = Some(list);
        self.ask_for_whole(cx);
    }

    fn ask_for_whole(&mut self, cx: &mut Context<Self>) {
        let page = self.opened.as_ref().and_then(|opened| opened.page);
        let Some(Origin::Album(id)) = page else {
            return;
        };
        if services(cx).network.read(cx).is_offline() {
            return;
        }
        let answer = services(cx).backend().album(id);
        self.asking = cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                network::heard(&answer, cx);
                // What is here can be listened to without knowing.
                this.whole = answer.ok().map(|album| album.songs.len());
                cx.notify();
            });
        });
    }

    fn title(&self) -> SharedString {
        let title = self.opened.as_ref().map(|opened| opened.title.clone());
        title.unwrap_or_else(|| "找不到了".into())
    }

    fn is_playing(&self, cx: &App) -> bool {
        groups::playing(&groups::source(self.title().to_string()), cx) == Some(true)
    }

    fn play_all(&self, cx: &mut Context<Self>) {
        if let Some(list) = &self.list {
            list.update(cx, |list, cx| list.play_all(cx));
        }
    }

    fn header(&self, window: &mut Window, cx: &mut Context<Self>) -> PageHeader {
        let kind = match self.part {
            LocalPart::Album(_) => "专辑",
            LocalPart::Artist(_) => "歌手",
            LocalPart::Folder(_) => "文件夹",
        };
        let header = PageHeader::new("header", &self.scroll, self.title()).small(
            format!("本地音乐里的{kind}"),
            |_, _, cx| back(cx),
            cx,
        );
        let Some(opened) = &self.opened else {
            return header.bare();
        };
        let songs = &opened.songs;
        let mut header = match &opened.path {
            Some(path) => header.bare().fact(shown(path)),
            None => {
                let (artwork, seed) = groups::picture(songs);
                let side = PageHeader::small_cover_size(window, cx);
                header.cover(artwork::cover(&artwork, seed, side, window, cx))
            }
        };
        if !opened.artist.is_empty() {
            header = header.fact(opened.artist.clone());
        }
        let count = songs.len();
        header = match self.whole {
            Some(whole) if whole > count => header.fact(format!(
                "有其中 {} 首，专辑共 {} 首",
                thousands(count),
                thousands(whole)
            )),
            _ => header.fact(format!("{} 首", thousands(count))),
        };
        let time: Duration = songs.iter().filter_map(|song| song.duration).sum();
        let bytes: u64 = songs.iter().map(|song| song.size).sum();
        header = header.fact(length(time)).fact(size(bytes));

        let entries = shelf(cx).read(cx).entries_of(songs);
        let plays = |entry: &Entry| {
            let song = entry.song.as_ref();
            song.is_some_and(|song| song.access.play == Playability::Playable)
        };
        let is_silent = !entries.iter().any(plays);
        let (label, icon) = if self.is_playing(cx) {
            ("暂停", IconName::PauseFilled)
        } else {
            ("播放全部", IconName::PlayFilled)
        };
        header = header
            .action(
                Button::new("play-all", label)
                    .icon(icon)
                    .variant(ButtonVariant::Primary)
                    .min_width(px(102.))
                    .disabled(is_silent)
                    .on_click(cx.listener(|this, _, _, cx| this.play_all(cx))),
            )
            .action(
                Button::new("shuffle-all", "随机播放")
                    .icon(IconName::Shuffle)
                    .disabled(is_silent)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(list) = &this.list {
                            list.update(cx, |list, cx| list.play_shuffled(cx));
                        }
                    })),
            );
        if let Some(route) = opened.page.and_then(page_of) {
            let label = match self.part {
                LocalPart::Artist(_) => "歌手页",
                _ => "完整专辑",
            };
            header = header.action(
                Button::new("whole", label).on_click(move |_, _, cx| navigator::go(route, cx)),
            );
        }
        if let Some(path) = opened.path.clone() {
            header = header.action(
                Button::new("explore", "在资源管理器里打开")
                    .icon(IconName::FolderOpen)
                    .on_click(move |_, _, cx| open_folder(path.to_path_buf(), cx)),
            );
        }
        header.action(
            IconButton::new("pick", IconName::ListChecks)
                .tooltip("多选")
                .on_click(cx.listener(|this, _, _, cx| {
                    let Some(list) = &this.list else {
                        return;
                    };
                    list.update(cx, |list, cx| {
                        if list.is_picking() {
                            list.drop_picks(cx);
                        } else {
                            list.start_picking(cx);
                        }
                    });
                })),
        )
    }
}

/// Where one came from, if that was the library.
fn back(cx: &mut App) {
    let Some(navigator) = navigator::installed(cx) else {
        return;
    };
    let is_before = navigator.read(cx).comes_from(Route::Local);
    if is_before {
        navigator.update(cx, |navigator, cx| navigator.go_back(cx));
    } else {
        navigator::go(Route::Local, cx);
    }
}

impl Page for PartPage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn headline(this: &Entity<Self>, window: &mut Window, cx: &mut App) -> Option<Headline> {
        let page = this.clone();
        let picture = {
            let opened = this.read(cx).opened.as_ref()?;
            opened
                .path
                .is_none()
                .then(|| groups::picture(&opened.songs))
        };
        let cover = match picture {
            Some((artwork, seed)) => artwork::cover(&artwork, seed, px(HEADLINE_COVER), window, cx),
            None => CoverArt::Sign(IconName::Folder),
        };
        Some(Headline {
            title: this.read(cx).title(),
            cover,
            playing: this.read(cx).is_playing(cx),
            play: Some(Rc::new(move |_, cx| {
                page.update(cx, |page, cx| page.play_all(cx));
            })),
        })
    }

    fn show_playing(this: &Entity<Self>, cx: &mut App) {
        this.update(cx, |this, cx| match &this.list {
            Some(list) => list.read(cx).show_playing(cx),
            None => this.shows_playing = true,
        });
    }
}

impl Render for PartPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = PageFrame::new("local-part", &self.scroll).child(self.header(window, cx));
        let is_ready = shelf(cx).read(cx).is_ready();
        let is_there = self.opened.as_ref().is_some_and(|it| !it.songs.is_empty());
        let page = match self.list.clone() {
            _ if !is_ready => frame.child(pending(&self.scroll, 960., "加入时间")),
            Some(list) if is_there => {
                let mut frame = frame
                    .child(div().child(list.clone()))
                    .guide(list.read(cx).guide(cx));
                for floating in SongList::above(&list, window, cx) {
                    frame = frame.above(floating);
                }
                frame
            }
            _ => frame.child(
                Message::new(IconName::Inbox, "它已经不在本地音乐里")
                    .action(
                        Button::new("back-to-local", "回到本地音乐").on_click(|_, _, cx| back(cx)),
                    )
                    .below(px(150.)),
            ),
        };
        ComponentUse::new(&META).tag(page)
    }
}
