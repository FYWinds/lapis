//! One album, artist or folder of the music on this machine: only what is here
//! of it, with the way to the whole in the catalogue.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, Render, SharedString, Window, div,
    prelude::*, px,
};
use lapis_model::{Album, LocalPart, Origin};
use lapis_store::CacheKey;
use lapis_ui::format::{length, size, thousands};
use lapis_ui::{
    Button, ComponentMeta, ComponentUse, CoverArt, IconName, Message, PageFrame, PageHeader,
    PageScroll, TrackColumn, component_meta,
};

use super::groups::{self, Opened, opened, page_of};
use super::list::{LIBRARY, library};
use super::shelf::{Renewed, Shelf, shelf};
use super::shown;
use crate::app::outside::open_folder;
use crate::data::artwork;
use crate::data::asked::Asked;
use crate::pages::listing::{headline, pick_button, play_button, shuffle_button};
use crate::playing::playback::Turned;
use crate::services::services;
use crate::shell::navigator::{self, HEADLINE_COVER, Headline, Page};
use crate::shell::route::Route;
use crate::song_list::{Entry, Moves, SongList};
use crate::text::{common, files_local};

static META: ComponentMeta = component_meta!("LocalPartPage");

pub struct PartPage {
    part: LocalPart,
    opened: Option<Opened>,
    list: Option<Entity<SongList>>,
    /// The album as it is in the catalogue. What is here can be listened to
    /// without knowing.
    whole: Option<Entity<Asked<Arc<Album>>>>,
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
            shows_playing: false,
            scroll: PageScroll::new(),
        };
        this.show(Moves::Jump, cx);
        this
    }

    fn renewed(&mut self, _: Entity<Shelf>, event: &Renewed, cx: &mut Context<Self>) {
        if let &Renewed::Songs(moves) = event {
            self.opened = opened(self.part, cx);
            self.show(moves, cx);
            cx.notify();
        }
    }

    fn entries(&self, cx: &mut Context<Self>) -> Option<Arc<[Entry]>> {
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

    fn show(&mut self, moves: Moves, cx: &mut Context<Self>) {
        let Some(entries) = self.entries(cx) else {
            return;
        };
        if let Some(list) = &self.list {
            return list.update(cx, |list, cx| list.renew(entries, moves, cx));
        }
        let mut spec = library(groups::part_source(self.part, &self.title()));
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
        let key = move || CacheKey::album(id);
        let whole = cx.new(|cx| Asked::shared(key, move |it| it.album(id), cx));
        cx.observe(&whole, |_, _, cx| cx.notify()).detach();
        self.whole = Some(whole);
    }

    fn title(&self) -> SharedString {
        let title = self.opened.as_ref().map(|opened| opened.title.clone());
        title.unwrap_or_else(|| files_local::lost_title().into())
    }

    fn header(&self, window: &mut Window, cx: &mut Context<Self>) -> PageHeader {
        let above = match self.part {
            LocalPart::Album(_) => files_local::one_album(),
            LocalPart::Artist(_) => files_local::one_artist(),
            LocalPart::Folder(_) => files_local::one_folder(),
        };
        let header =
            PageHeader::new("header", &self.scroll, self.title()).small(above, |_, _, cx| back(cx));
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
        let whole = self.whole.as_ref().and_then(|it| it.read(cx).value());
        header = match whole.map(|album| album.songs.len()) {
            Some(whole) if whole > count => header.fact(files_local::part_of_album(
                thousands(count),
                thousands(whole),
            )),
            _ => header.fact(common::songs(thousands(count))),
        };
        let bytes: u64 = songs.iter().map(|song| song.size).sum();
        let list = self.list.as_ref();
        let known = list.map(|list| (list.read(cx).known(), list.read(cx).len()));
        let (known, all) = known.unwrap_or_default();
        header = header.fact(length(known.length)).fact(size(bytes));

        let is_silent = known.blocked == all;
        header = header
            .action(play_button(list, cx).disabled(is_silent))
            .action(shuffle_button(list, cx).disabled(is_silent));
        if let Some(route) = opened.page.and_then(page_of) {
            let label = match self.part {
                LocalPart::Artist(_) => files_local::artist_page(),
                _ => files_local::whole_album(),
            };
            header = header.action(
                Button::new("whole", label).on_click(move |_, _, cx| navigator::go(route, cx)),
            );
        }
        if let Some(path) = opened.path.clone() {
            header = header.action(
                Button::new("explore", common::show_in_folder())
                    .icon(IconName::FolderOpen)
                    .on_click(move |_, _, cx| open_folder(path.to_path_buf(), cx)),
            );
        }
        header.action(pick_button(cx.listener(|this, _, _, cx| {
            if let Some(list) = &this.list {
                list.update(cx, SongList::toggle_picking);
            }
        })))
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
        let page = this.read(cx);
        let (title, list) = (page.title(), page.list.clone());
        let opened = page.opened.as_ref()?;
        let picture = (opened.path.is_none()).then(|| groups::picture(&opened.songs));
        let cover = match picture {
            Some((artwork, seed)) => artwork::cover(&artwork, seed, px(HEADLINE_COVER), window, cx),
            None => CoverArt::Sign(IconName::Folder),
        };
        Some(headline(title, cover, list, cx))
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
            _ if !is_ready => frame.child(LIBRARY.pending(&self.scroll)),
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
                Message::new(IconName::Inbox, files_local::gone())
                    .action(
                        Button::new("back-to-local", files_local::gone_back())
                            .on_click(|_, _, cx| back(cx)),
                    )
                    .below(px(150.)),
            ),
        };
        ComponentUse::new(&META).tag(page)
    }
}
