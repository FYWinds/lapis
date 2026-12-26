//! What the pages with daily songs have in common: the header, the list, and the
//! actions on it.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, Context, Div, Entity, FontWeight, IntoElement, Window, div, prelude::*, px, relative,
};
use lapis_model::{
    DailySong, DislikeReason, MetIn, Playability, PlaylistId, PlaylistSummary, Song, SongId, Track,
};
use lapis_player::queue::Source;
use lapis_store::Pin;
use lapis_ui::{
    ActiveTheme, Button, CoverArt, DropdownMenu, IconButton, IconName, Menu, MenuItem, PageFrame,
    PageScroll, Skeleton, Toast, TrackColumn, TrackRow, TrackTable, Wording, format, metrics,
    page_width, toast,
};

use crate::data::arrangement;
use crate::pages::listing::{self, Listing};
use crate::playing::playback::Turned;
use crate::playing::roaming;
use crate::services::services;
use crate::shell::account::{self, Act};
use crate::shell::navigator::{self, Headline};
use crate::shell::route::Route;
use crate::song_list::{Entry, ListSpec};
use crate::things::song_actions;
use crate::{dialogs, text, words};

/// Number of placeholder rows shown while loading.
const PENDING: usize = 10;
/// At or below this page width, the picture in the header is smaller.
const NARROW: f32 = 620.;

pub fn is_narrow(window: &Window, cx: &App) -> bool {
    page_width(window, cx) <= px(NARROW)
}

/// The songs on screen.
pub struct Shown {
    pub songs: Vec<DailySong>,
    pub listing: Listing,
    reasons: HashMap<SongId, roaming::Reasons>,
}

impl Shown {
    /// The page is redrawn when playback or the library changes.
    pub fn new<P: 'static>(scroll: &PageScroll, cx: &mut Context<P>) -> Self {
        let (playback, library) = {
            let services = services(cx);
            (services.playback.clone(), services.library.clone())
        };
        cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify())
            .detach();
        // The save button shows whether the playlist exists in the library.
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        Self {
            songs: Vec::new(),
            listing: Listing::new(scroll),
            reasons: HashMap::new(),
        }
    }

    /// Removes the songs, before those of another list are shown.
    pub fn clear(&mut self) {
        self.songs.clear();
        self.listing.clear();
    }

    pub fn headline(&self, title: impl Into<Wording>, cx: &App) -> Headline {
        let songs = self.listing.songs().filter(|_| !self.songs.is_empty());
        listing::headline(title, CoverArt::default(), songs.cloned(), cx)
    }

    pub fn at(&self, song: SongId) -> Option<usize> {
        self.songs.iter().position(|daily| daily.song.id == song)
    }

    pub fn entries(&self) -> Arc<[Entry]> {
        self.songs.iter().map(entry).collect()
    }

    /// The rows, or placeholders until there are any.
    pub fn rows(
        &self,
        frame: PageFrame,
        scroll: &PageScroll,
        window: &mut Window,
        cx: &mut App,
    ) -> PageFrame {
        match self.listing.songs().filter(|_| !self.songs.is_empty()) {
            Some(list) => self.listing.frame(frame.child(list.clone()), window, cx),
            None => frame.child(TrackTable::new("pending", PENDING, scroll, |at, _, _| {
                TrackRow::loading(at, at)
            })),
        }
    }
}

pub fn entry(song: &DailySong) -> Entry {
    Entry::new(Track::Song(song.song.id))
}

/// The title of a page, with a line in smaller type above it.
pub fn heading(
    above: impl IntoElement,
    title: impl IntoElement,
    scroll: &PageScroll,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(5.))
        .child(
            div()
                .text_size(theme.text_emphasis)
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_secondary)
                .child(above),
        )
        .child(
            div()
                .relative()
                .text_size(theme.text_display)
                .line_height(relative(1.3))
                .font_weight(FontWeight::BOLD)
                .child(scroll.title_marker())
                .child(title),
        )
}

pub trait DailySongs: Sized + 'static {
    const PIN: Pin;
    const MET: MetIn;

    /// The title of the page, also used in the sidebar.
    fn name() -> &'static str;

    /// The label of the action that dislikes a song.
    fn dislike_label() -> &'static str;

    fn shown(&self) -> &Shown;
    fn shown_mut(&mut self) -> &mut Shown;

    /// What the songs are played from.
    fn source(&self) -> Source;

    /// The name of the playlist the songs are saved to.
    fn playlist_name(&self) -> String;

    /// Sends the dislike. The song stays in the list.
    fn dislike(&mut self, song: SongId, reason: DislikeReason, cx: &mut Context<Self>) {
        let shown = self.shown();
        let Some(at) = shown.at(song) else {
            return;
        };
        let alg = shown.songs[at].alg.clone();
        let answer = services(cx).ask(|it| it.dislike_daily(song, Self::MET, alg, reason.clone()));
        cx.spawn(async move |_, cx| {
            let answer = answer.await;
            cx.update(|cx| match answer {
                Ok(_) => tell_disliked(song, reason, cx),
                Err(error) => {
                    toast(cx, words::failed(text::playing::dislike_failed(), &error));
                }
            });
        })
        .detach();
    }

    // The list.

    /// Shows other songs. Sorting and selection are kept until the list is
    /// [cleared](Shown::clear).
    fn show(&mut self, songs: Vec<DailySong>, cx: &mut Context<Self>) {
        let known = songs.iter().map(|daily| daily.song.clone());
        let store = services(cx).songs.clone();
        store.update(cx, |store, cx| store.add(known, cx));
        let has_reasons = songs.iter().any(|daily| daily.reason.is_some());
        let source = self.source();
        let shown = self.shown_mut();
        shown.songs = songs;
        let entries = shown.entries();
        let spec = |cx: &mut Context<Self>| Self::spec(source, has_reasons, cx);
        shown.listing.show(entries, spec, cx);
    }

    fn spec(source: Source, has_reasons: bool, cx: &mut Context<Self>) -> ListSpec {
        let mut spec = ListSpec::new(source);
        spec.columns = Rc::new(move |_, _| {
            use TrackColumn::*;
            let mut columns = vec![Index, Cover, Title, Reason, Album, Like, Duration];
            columns.retain(|column| has_reasons || *column != Reason);
            columns
        });
        let (page, about) = (cx.entity().downgrade(), cx.entity().downgrade());
        spec.dress = Some(Rc::new(move |row: TrackRow, track, cx| {
            let Track::Song(song) = track else {
                return row;
            };
            let reason = page.read_with(cx, |page, _| {
                let shown = page.shown();
                shown.songs[shown.at(song)?].reason.clone()
            });
            let page = page.clone();
            row.reason(reason.ok().flatten().map(Into::into)).choice(
                "dislike",
                IconName::ThumbsDown,
                Self::dislike_label(),
                None,
                move |_, cx| {
                    page.update(cx, |page, cx| page.choose_reason(song, cx))
                        .unwrap_or_default()
                },
            )
        }));
        spec.also = Some(Rc::new(move |picks, cx| {
            let [pick] = picks else {
                return None;
            };
            let song = pick.id()?;
            let menu = about
                .update(cx, |page, cx| page.choose_reason(song, cx))
                .ok()?;
            Some(
                MenuItem::new(Self::dislike_label())
                    .icon(IconName::ThumbsDown)
                    .submenu(menu),
            )
        }));
        spec
    }

    /// The menu for choosing why the user dislikes a song. The reasons come from
    /// the service and are requested when first needed.
    fn choose_reason(&mut self, song: SongId, cx: &mut Context<Self>) -> Menu {
        let reasons = (self.shown_mut().reasons.entry(song))
            .or_insert_with(|| roaming::dislike_reasons(song, Self::MET, cx));
        let page = cx.entity().downgrade();
        let choose = move |reason, cx: &mut App| {
            let _ = page.update(cx, |page, cx| page.dislike(song, reason, cx));
        };
        roaming::reasons_menu(reasons, choose, cx)
    }

    // The header.

    /// The header of the page. `picture` is shown before the other parts. While
    /// the page `waits` for the songs, there are placeholders for the parts that
    /// depend on them.
    fn header(
        &self,
        picture: Option<Div>,
        heading: Div,
        waits: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let is_narrow = is_narrow(window, cx);
        let songs = &self.shown().songs;
        let theme = cx.theme();
        let words = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(5.))
            .line_height(relative(1.4))
            .child(heading);
        let words = if !songs.is_empty() {
            let length: Duration = songs.iter().map(|daily| daily.song.duration).sum();
            let facts = div()
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .child(format!(
                    "{} · {}",
                    text::common::songs(songs.len()),
                    format::length(length)
                ));
            words.child(facts).child(self.actions(is_narrow, cx))
        } else if waits {
            let button = || Skeleton::new().w(px(102.)).h(px(32.)).rounded(px(8.));
            words
                .child(
                    div()
                        .h(px(17.))
                        .flex()
                        .items_center()
                        .child(Skeleton::bar(px(130.), px(9.))),
                )
                .child(
                    div()
                        .pt(px(8.))
                        .flex()
                        .gap(px(8.))
                        .child(button())
                        .child(button()),
                )
        } else {
            words
        };
        div()
            .px(px(metrics::GUTTER))
            .pt(px(18.))
            .pb(px(22.))
            .flex()
            .items_end()
            .gap(px(if is_narrow { 16. } else { 28. }))
            .children(picture)
            .child(words)
    }

    /// The playlist to which the songs were saved.
    fn saved(&self, cx: &App) -> Option<PlaylistId> {
        let name = self.playlist_name();
        let mut own = services(cx).library.read(cx).own_playlists();
        own.find(|playlist| *playlist.title == *name)
            .map(|playlist| playlist.id)
    }

    fn save(&self, cx: &mut App) {
        if let Some(id) = self.saved(cx) {
            return navigator::go(Route::Playlist(id), cx);
        }
        let songs = self.shown().songs.iter().map(|daily| daily.song.id);
        let name = self.playlist_name();
        dialogs::save_as(&name, songs.collect(), |_: PlaylistSummary, _| {}, cx);
    }

    fn actions(&self, is_narrow: bool, cx: &mut Context<Self>) -> Div {
        let (save, mark) = match self.saved(cx) {
            Some(_) => (text::daily::save_done(), IconName::Check),
            None => (text::daily::save(), IconName::ListPlus),
        };
        let this = cx.entity();
        let listing = &self.shown().listing;
        let pick = (!is_narrow).then(|| {
            // This action is also in the menu.
            listing::pick_button(cx.listener(|this, _, _, cx| {
                this.shown().listing.toggle_picking(cx);
            }))
        });
        div()
            .pt(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(listing.play_button(cx))
            .child(listing.shuffle_button(cx))
            .child(
                Button::new("save", save)
                    .icon(mark)
                    .locked(account::locked(Act::Keep, cx))
                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
            )
            .children(pick)
            .child(DropdownMenu::new(
                "more",
                IconButton::new("more-button", IconName::Ellipsis).tooltip(text::common::more()),
                move |_, cx| menu(&this, cx),
            ))
    }
}

fn menu<P: DailySongs>(this: &Entity<P>, cx: &App) -> Menu {
    let (pick, all, keep) = (this.clone(), this.clone(), this.clone());
    Menu::new()
        .item(arrangement::pin_item(P::PIN, P::name().into(), cx))
        .item(
            MenuItem::new(text::common::select_many())
                .icon(IconName::ListChecks)
                .on_select(move |_, cx| {
                    pick.update(cx, |page, cx| page.shown().listing.toggle_picking(cx));
                }),
        )
        .item(
            MenuItem::new(text::common::download_all())
                .icon(IconName::Download)
                .on_select(move |_, cx| {
                    let songs = all.read(cx).shown().songs.iter();
                    let songs = songs.map(|daily| Arc::new(daily.song.clone()));
                    let plays = |song: &Arc<Song>| song.access.play == Playability::Playable;
                    song_actions::download(songs.filter(plays).collect(), cx);
                }),
        )
        .item(
            account::needs_account(
                MenuItem::new(text::daily::add_to_playlist()).icon(IconName::ListEnd),
                cx,
            )
            .on_select(move |_, cx| {
                let songs = keep.read(cx).shown().songs.iter();
                let songs = songs.map(|daily| daily.song.id).collect();
                dialogs::collect(songs, cx);
            }),
        )
}

fn tell_disliked(song: SongId, reason: DislikeReason, cx: &mut App) {
    let said = Toast::new(roaming::effect(&reason)).icon(IconName::ThumbsDown);
    if !reason.undoable {
        return toast(cx, said);
    }
    let back = move |_: &mut Window, cx: &mut App| {
        let undone = services(cx).ask(|it| it.undo_dislike(song, reason.clone()));
        cx.spawn(async move |cx| {
            let undone = undone.await;
            cx.update(|cx| match undone {
                Ok(()) => toast(cx, Toast::new(text::daily::undone()).icon(IconName::Undo)),
                Err(error) => {
                    toast(cx, words::failed(text::common::not_undone(), &error));
                }
            });
        })
        .detach();
    };
    toast(cx, said.action(text::common::undo(), back));
}
