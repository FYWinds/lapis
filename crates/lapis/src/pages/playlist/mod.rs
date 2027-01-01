//! The playlist page, with songs, comments and details.

mod changes;
mod often;

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, Render, SharedString, Task,
    WeakEntity, Window, div, prelude::*, px,
};
use lapis_model::{
    ErrorKind, Phase, Playlist, PlaylistId, PlaylistKind, SongId, SongTagGroup, Thread, Track,
};
use lapis_store::{CacheKey, Pin, SongChange};
use lapis_ui::format::{self, Calendar, thousands};
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, Chip, ComponentMeta, ComponentUse, DropdownMenu,
    IconButton, IconName, Menu, MenuItem, Message, PageFrame, PageHeader, PageScroll, Popover,
    ShownToast, Tabs, Toast, TrackRow, TrackTable, Wording, component_meta, metrics, page_width,
    show_toast, toast,
};

use self::changes::ChangesDialog;
use self::often::Often;
use super::common::{self, Facts};
use super::listing::{self, Listing};
use super::review;
use crate::comments::Comments;
use crate::data::asked::{Answered, Asked};
use crate::data::library::{LibraryEvent, SongsChange};
use crate::data::scripts;
use crate::data::{ahead, arrangement, artwork, availability};
use crate::messages::share::{self, Parcel};
use crate::playing::playback::{self, Turned};
use crate::services::services;
use crate::shell::account::{self, Act};
use crate::shell::navigator;
use crate::shell::navigator::{HEADLINE_COVER, Headline, Page};
use crate::shell::route::Route;
use crate::song_list::{Entry, Gone, ListSpec, Moved, SongList, TakingOut, TakingOutRun};
use crate::things::song_actions;
use crate::things::tag_picker::{PickedTags, PickerGroup, TagPicker};
use crate::things::{self, Thing};
use crate::{dialogs, search, text, words};

static META: ComponentMeta = component_meta!("PlaylistPage");

/// The total length is not shown for more songs than this, because all of them
/// would have to be loaded first.
const SUMMED: usize = 1_000;
/// Number of placeholder rows shown while loading.
const PENDING: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Songs,
    Comments,
    Details,
}

/// Filters the liked songs by one or more tags.
struct TagFilter {
    picker: Entity<TagPicker>,
    groups: Entity<Asked<Vec<SongTagGroup>>>,
}

pub struct PlaylistPage {
    id: PlaylistId,
    asked: Entity<Asked<Arc<Playlist>>>,
    /// The playlist as currently shown.
    playlist: Option<Arc<Playlist>>,
    /// Loads the songs that are not on screen.
    completing: Task<()>,
    listing: Listing,
    comments: Option<Entity<Comments>>,
    often: Option<Entity<Often>>,
    filter: Option<TagFilter>,
    tab: Tab,
    /// When the tab was last switched.
    turned: Option<Instant>,
    /// Songs that were unliked on this page and can be restored.
    unliked: HashMap<SongId, (Rc<Gone>, ShownToast)>,
    /// Songs that became unavailable or available again, for the account's own
    /// playlists.
    changes: Rc<[SongChange]>,
    /// The track to scroll to again when the songs are up to date.
    sought: Option<Track>,
    scroll: PageScroll,
}

impl PlaylistPage {
    pub fn new(id: PlaylistId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // The play buttons show whether this playlist is playing.
        let (playback, library) = {
            let services = services(cx);
            (services.playback.clone(), services.library.clone())
        };
        cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify())
            .detach();
        cx.subscribe(&library, Self::library_changed).detach();
        // The subscribe button shows whether the playlist is in the library.
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        let changes = services(cx).song_changes.clone();
        cx.observe(&changes, |this, _, cx| this.find_changes(cx))
            .detach();
        let scroll = PageScroll::new();
        let asked = common::ask(|cx| Asked::playlist(id, cx), Self::look, cx);
        cx.subscribe(&asked, move |_, asked, _: &Answered, cx| {
            let load = asked.read(cx).load();
            if let (Phase::Ready, Some(playlist)) = (load.phase(), load.value().cloned()) {
                library.update(cx, |library, cx| library.note_contents(&playlist, cx));
            }
        })
        .detach();
        Self {
            id,
            asked,
            playlist: None,
            completing: Task::ready(()),
            listing: Listing::new(&scroll).searched(text::playlist::find(), window, cx),
            comments: None,
            often: None,
            filter: None,
            tab: Tab::Songs,
            turned: None,
            unliked: HashMap::new(),
            changes: Rc::new([]),
            sought: None,
            scroll,
        }
    }

    fn library_changed(
        &mut self,
        _: Entity<crate::data::library::Library>,
        event: &LibraryEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            LibraryEvent::Songs(id) if *id == self.id => self.ask_again(cx),
            LibraryEvent::Edited(new) if new.summary.id == self.id => {
                let change = |playlist: &mut Arc<Playlist>| {
                    let playlist = Arc::make_mut(playlist);
                    playlist.summary.title = new.summary.title.clone();
                    playlist.summary.artwork = new.summary.artwork.clone();
                    playlist.summary.private = new.summary.private;
                    playlist.description = new.description.clone();
                    playlist.tags = new.tags.clone();
                };
                self.asked.update(cx, |asked, cx| asked.change(change, cx));
            }
            LibraryEvent::StillLiked(song) => {
                if let (Some((gone, said)), Some(songs)) =
                    (self.unliked.remove(song), self.listing.songs())
                {
                    said.withdraw(cx);
                    songs.update(cx, |songs, cx| songs.put_back(&gone, cx));
                }
            }
            LibraryEvent::Songs(_)
            | LibraryEvent::Kept
            | LibraryEvent::Contents
            | LibraryEvent::Leaving(_)
            | LibraryEvent::TakenBack(..)
            | LibraryEvent::Edited(_) => {}
        }
    }

    // Loading.

    fn ask_again(&mut self, cx: &mut Context<Self>) {
        self.asked.update(cx, |asked, cx| asked.again(cx));
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        let before = self.playlist.take();
        self.playlist = self.asked.read(cx).value().cloned();
        match self.playlist.clone() {
            Some(playlist) => self.show(&playlist, before.as_ref(), cx),
            // The playlist is no longer available.
            None => self.listing.clear(),
        }
        if !self.asked.read(cx).load().is_loading() {
            self.sought = None;
        }
        cx.notify();
    }

    fn show(
        &mut self,
        playlist: &Arc<Playlist>,
        before: Option<&Arc<Playlist>>,
        cx: &mut Context<Self>,
    ) {
        if before.is_some_and(|before| Arc::ptr_eq(before, playlist)) {
            return;
        }
        if *self.asked.read(cx).load().phase() == Phase::Ready {
            self.completing = ahead::complete(playlist, cx);
        }
        let songs = services(cx).songs.clone();
        songs.update(cx, |songs, cx| songs.add(playlist.songs.clone(), cx));
        let is_same = before.is_some_and(|before| before.entries == playlist.entries);
        if !is_same {
            if is_mine(playlist.summary.kind) {
                availability::watch(&playlist.entries, &services(cx).engine.profile());
            }
            self.find_changes(cx);
        }
        if !is_same || self.listing.songs().is_none() {
            let entries = playlist.entries.iter().map(Entry::from).collect();
            self.listing
                .show(entries, |cx| Self::spec(playlist, cx), cx);
            if let (Some(track), Some(songs)) = (self.sought, self.listing.songs()) {
                songs.update(cx, |songs, cx| songs.show_track(track, cx));
            }
        }
    }

    /// Scrolls to a track, whatever tab, search or filter hides it.
    fn show_track(&mut self, track: Track, window: &mut Window, cx: &mut Context<Self>) {
        // The rows may still change, or be missing.
        self.sought = (self.asked.read(cx).load().is_loading()).then_some(track);
        self.turn_to(Tab::Songs, cx);
        if let Some(filter) = &self.filter {
            filter.picker.update(cx, |it, cx| it.clear(cx));
        }
        self.listing.show_track(track, window, cx);
    }

    /// Finds the changed songs that are in this playlist.
    fn find_changes(&mut self, cx: &mut Context<Self>) {
        let playlist = self.playlist.as_ref();
        let Some(playlist) = playlist.filter(|it| is_mine(it.summary.kind)) else {
            return;
        };
        let all = services(cx).song_changes.read(cx).all();
        let changed: HashSet<SongId> = all.iter().map(|change| change.song).collect();
        let songs = playlist.entries.iter().map(|entry| entry.song);
        let here: HashSet<SongId> = songs.filter(|song| changed.contains(song)).collect();
        let changes = all.iter().filter(|change| here.contains(&change.song));
        self.changes = changes.cloned().collect();
        cx.notify();
    }

    /// The available song actions depend on who owns the playlist.
    fn spec(playlist: &Playlist, cx: &mut Context<Self>) -> ListSpec {
        let mut spec = ListSpec::new(playback::source(&playlist.summary));
        let page = cx.entity().downgrade();
        match playlist.summary.kind {
            PlaylistKind::Own => {
                let removing = page.clone();
                spec.taking_out = Some(TakingOut {
                    icon: IconName::Trash,
                    label: text::playlist::remove_songs(),
                    short: text::common::remove(),
                    is_harmless: false,
                    run: TakingOutRun::AtOnce(Rc::new(move |list, gone, cx| {
                        let _ = removing.update(cx, |page, cx| page.remove(list, gone, cx));
                    })),
                });
                spec.on_order = Some(Rc::new(move |list, moved, cx| {
                    let _ = page.update(cx, |page, cx| page.order(list, moved, cx));
                }));
            }
            PlaylistKind::Liked => {
                spec.taking_out = Some(TakingOut {
                    icon: IconName::HeartOff,
                    label: text::common::unlike(),
                    short: text::common::unlike(),
                    is_harmless: false,
                    run: TakingOutRun::AtOnce(Rc::new(move |list, gone, cx| {
                        let _ = page.update(cx, |page, cx| page.unlike(list, gone, cx));
                    })),
                });
            }
            PlaylistKind::Subscribed | PlaylistKind::Other => {}
        }
        spec
    }

    // Editing the songs.

    fn remove(&mut self, list: WeakEntity<SongList>, gone: Rc<Gone>, cx: &mut Context<Self>) {
        let id = self.id;
        let library = services(cx).library.clone();
        let change = SongsChange::Remove(gone.songs.clone());
        let answer = library.update(cx, |library, cx| library.change_songs(id, change, cx));
        let (back, restored) = (list.clone(), gone.clone());
        let said = match only(&gone) {
            Some(title) => text::common::removed_song(title),
            None => text::common::removed_songs(gone.songs.len()),
        };
        let said = Toast::new(said).icon(IconName::Trash);
        let said = show_toast(
            cx,
            said.action(text::common::undo(), move |_, cx| {
                let _ = back.update(cx, |list, cx| list.put_back(&restored, cx));
                let library = services(cx).library.clone();
                let answer = library.update(cx, |library, cx| {
                    let (songs, before) = (restored.songs.clone(), restored.all.clone());
                    library.restore_songs(id, songs, before, cx)
                });
                let (list, gone) = (back.clone(), restored.clone());
                cx.spawn(async move |cx| {
                    let answer = answer.await;
                    cx.update(|cx| {
                        if let Err(error) = &answer {
                            toast(cx, words::failed(text::common::not_undone(), error));
                        }
                        if answer.is_err() || !gone.fits(&list, cx) {
                            library.update(cx, |library, cx| library.tell_songs(id, cx));
                        }
                    });
                })
                .detach();
            }),
        );
        cx.spawn(async move |_, cx| {
            let answer = answer.await;
            cx.update(|cx| {
                if let Err(error) = answer {
                    said.withdraw(cx);
                    let _ = list.update(cx, |list, cx| list.put_back(&gone, cx));
                    toast(cx, words::failed(text::playlist::not_removed(), &error));
                }
                // The list may have been loaded before the songs were removed.
                if !gone.fits(&list, cx) {
                    library.update(cx, |library, cx| library.tell_songs(id, cx));
                }
            });
        })
        .detach();
    }

    fn unlike(&mut self, list: WeakEntity<SongList>, gone: Rc<Gone>, cx: &mut Context<Self>) {
        let library = services(cx).library.clone();
        library.update(cx, |library, cx| {
            for &song in &gone.songs {
                library.set_liked(song, false, cx);
            }
        });
        let page = cx.entity().downgrade();
        let said = match only(&gone) {
            Some(title) => text::playlist::unliked_song(title),
            None => text::playlist::unliked_songs(gone.songs.len()),
        };
        let said = Toast::new(said).icon(IconName::HeartOff);
        let back = gone.clone();
        let said = show_toast(
            cx,
            said.action(text::common::undo(), move |_, cx| {
                let library = services(cx).library.clone();
                library.update(cx, |library, cx| {
                    // Each song is added at the top, so like the first one last.
                    for &song in back.songs.iter().rev() {
                        library.set_liked(song, true, cx);
                    }
                });
                let _ = list.update(cx, |list, cx| list.put_back(&back, cx));
                if !back.fits(&list, cx) {
                    let songs = back.songs.clone();
                    let sent = library.update(cx, |library, cx| library.likes_sent(songs, cx));
                    let page = page.clone();
                    cx.spawn(async move |cx| {
                        sent.await;
                        page.update(cx, Self::ask_again)
                    })
                    .detach();
                }
                let _ = page.update(cx, |page, _| {
                    page.unliked
                        .retain(|_, (other, _)| !Rc::ptr_eq(other, &back));
                });
            }),
        );
        for &song in &gone.songs {
            self.unliked.insert(song, (gone.clone(), said));
        }
    }

    fn order(&mut self, list: WeakEntity<SongList>, moved: Moved, cx: &mut Context<Self>) {
        let id = self.id;
        let library = services(cx).library.clone();
        let change = SongsChange::Order(moved.songs.clone());
        let answer = library.update(cx, |library, cx| library.change_songs(id, change, cx));
        let moved = Rc::new(moved);
        let page = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let answer = answer.await;
            cx.update(|cx| match answer {
                Ok(()) => {
                    let said = Toast::new(text::playlist::order_saved()).icon(IconName::Check);
                    toast(
                        cx,
                        said.action(text::common::undo(), move |_, cx| {
                            Self::order_back(id, &list, &moved, &page, cx);
                        }),
                    );
                }
                Err(error) => Self::not_ordered(&error, &list, &moved, &page, cx),
            });
        })
        .detach();
    }

    fn order_back(
        id: PlaylistId,
        list: &WeakEntity<SongList>,
        moved: &Rc<Moved>,
        page: &WeakEntity<Self>,
        cx: &mut App,
    ) {
        let _ = list.update(cx, |list, cx| list.move_back(moved, cx));
        let library = services(cx).library.clone();
        let change = SongsChange::Order(moved.back.clone());
        let answer = library.update(cx, |library, cx| library.change_songs(id, change, cx));
        let (list, moved, page) = (list.clone(), moved.clone(), page.clone());
        cx.spawn(async move |cx| {
            let answer = answer.await;
            cx.update(|cx| {
                if let Err(error) = &answer {
                    toast(cx, words::failed(text::common::not_undone(), error));
                }
                if answer.is_err() || !moved.fits(&list, cx) {
                    let _ = page.update(cx, |page, cx| page.ask_again(cx));
                }
            });
        })
        .detach();
    }

    fn not_ordered(
        error: &lapis_model::Error,
        list: &WeakEntity<SongList>,
        moved: &Rc<Moved>,
        page: &WeakEntity<Self>,
        cx: &mut App,
    ) {
        let _ = list.update(cx, |list, cx| list.move_back(moved, cx));
        if error.kind == ErrorKind::Outdated {
            toast(cx, Toast::new(text::playlist::changed_elsewhere()));
            let _ = page.update(cx, |page, cx| page.ask_again(cx));
        } else {
            toast(cx, words::failed(text::playlist::order_not_saved(), error));
        }
    }

    // Header actions.

    fn turn_to(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab == tab {
            return;
        }
        self.tab = tab;
        self.turned = Some(Instant::now());
        self.listing.set_shown(tab == Tab::Songs, cx);
        if let Some(songs) = self.listing.songs().filter(|_| tab == Tab::Details) {
            songs.update(cx, |songs, cx| songs.fill(cx));
        }
        cx.notify();
    }

    fn is_subscribed(&self, cx: &App) -> bool {
        let library = services(cx).library.read(cx);
        (library.playlist(self.id)).is_some_and(|it| it.kind == PlaylistKind::Subscribed)
    }

    fn subscribe(&mut self, cx: &mut Context<Self>) {
        let Some(playlist) = &self.playlist else {
            return;
        };
        let subscribed = !self.is_subscribed(cx);
        dialogs::subscribe(playlist.summary.clone(), subscribed, cx);
    }

    fn menu(this: &Entity<Self>, cx: &App) -> Menu {
        let page = this.read(cx);
        let Some(playlist) = &page.playlist else {
            return Menu::new();
        };
        let (id, title) = (page.id, playlist.summary.title.clone());
        let Some(songs) = page.listing.songs() else {
            return Menu::new();
        };
        let is_empty = songs.read(cx).is_empty();
        let (play, shuffle) = (songs.clone(), songs.clone());
        let thing = Thing::from(&playlist.summary);
        let share = Parcel::of(&thing, cx).map(|parcel| share::item(parcel, cx));
        let link = title.clone();
        let menu = Menu::new()
            .item(
                MenuItem::new(text::common::play())
                    .icon(IconName::Play)
                    .disabled(is_empty)
                    .on_select(move |_, cx| play.update(cx, |songs, cx| songs.play_anew(cx))),
            )
            .item(
                MenuItem::new(text::common::shuffle())
                    .icon(IconName::Shuffle)
                    .disabled(is_empty)
                    .on_select(move |_, cx| {
                        shuffle.update(cx, |songs, cx| songs.play_shuffled(cx));
                    }),
            )
            .separator();
        let pin = match playlist.summary.kind {
            PlaylistKind::Liked => Pin::Liked,
            _ => Pin::Playlist(id),
        };
        let name = SharedString::from(title.clone());
        let menu = if review::is_possible(playlist.summary.kind) {
            menu.item(review::item(id).disabled(is_empty)).separator()
        } else {
            menu
        };
        let menu = menu.item(arrangement::pin_item(pin, name, cx));
        let menu = share
            .into_iter()
            .fold(menu, Menu::item)
            .item(
                MenuItem::new(text::common::copy_link())
                    .icon(IconName::Link)
                    .on_select(move |_, cx| song_actions::copy_link("playlist", id.0, &link, cx)),
            )
            .item(
                MenuItem::new(text::common::download_all())
                    .icon(IconName::Download)
                    .disabled(is_empty)
                    .on_select(move |_, cx| things::download(&thing, cx)),
            );
        if playlist.summary.kind != PlaylistKind::Own {
            return menu;
        }
        menu.separator().item(
            MenuItem::new(text::common::delete_playlist())
                .icon(IconName::Trash)
                .danger()
                .on_select(move |_, cx| dialogs::delete_playlist(id, title.clone(), cx)),
        )
    }

    // Rendering.

    /// Total length of the songs, once all of them are loaded.
    fn length(&self, cx: &App) -> Option<Duration> {
        let songs = self.listing.songs()?.read(cx);
        let known = songs.known();
        let is_whole = known.missing == 0 && known.failed == 0;
        (is_whole && (1..=SUMMED).contains(&songs.len())).then_some(known.length)
    }

    fn header(
        &self,
        playlist: &Playlist,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let summary = &playlist.summary;
        let count = self.listing.len(cx);
        let is_empty = count == 0;
        let size = PageHeader::cover_size(window, cx);
        let cover = artwork::cover(&summary.artwork, summary.id.0, size, window, cx);
        let title = Wording::new(summary.title.clone(), scripts::sentence(&summary.title, cx));
        let mut header = PageHeader::new("header", &self.scroll, title)
            .cover(cover)
            .kind(if summary.private {
                text::playlist::private()
            } else {
                text::common::playlist()
            })
            .introduction(playlist.description.clone())
            .fact(text::common::songs(count));
        if let Some(owner) = &summary.owner {
            header = common::owner(header, owner, window, cx);
        }
        // The liked songs playlist was created with the account, so its date
        // is not useful.
        if summary.kind != PlaylistKind::Liked {
            let day = Calendar::now().date(playlist.created_at);
            header = header.made(text::playlist::created_on(day));
        }
        if let Some(length) = self.length(cx) {
            header = header.fact(format::length(length));
        }
        if summary.play_count > 0 {
            header = header.fact(text::common::plays(format::count(summary.play_count)));
        }

        let subscribe = (!is_mine(summary.kind)).then(|| {
            let (label, icon) = if self.is_subscribed(cx) {
                (text::common::saved(), IconName::Check)
            } else {
                (text::common::save(), IconName::Plus)
            };
            Button::new("subscribe", label)
                .icon(icon)
                .locked(account::locked(Act::Keep, cx))
                .on_click(cx.listener(|this, _, _, cx| this.subscribe(cx)))
        });
        let pick = (!is_empty).then(|| {
            listing::pick_button(cx.listener(|this, _, _, cx| {
                this.turn_to(Tab::Songs, cx);
                this.listing.toggle_picking(cx);
            }))
        });
        let edit = (summary.kind == PlaylistKind::Own).then(|| {
            IconButton::new("edit", IconName::Pencil)
                .tooltip(text::common::edit_playlist())
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(playlist) = &this.playlist {
                        dialogs::edit_playlist(Playlist::clone(playlist), cx);
                    }
                }))
        });
        header = header
            .action(self.listing.play_button(cx))
            .action(self.listing.shuffle_button(cx));
        if let Some(subscribe) = subscribe {
            header = header.action(subscribe);
        }
        if let Some(pick) = pick {
            header = header.action(pick);
        }
        if let Some(edit) = edit {
            header = header.action(edit);
        }
        let this = cx.entity();
        header.action(DropdownMenu::new(
            "more",
            IconButton::new("more-button", IconName::Ellipsis).tooltip(text::common::more()),
            move |_, cx| Self::menu(&this, cx),
        ))
    }

    fn tabs(kind: PlaylistKind) -> impl Iterator<Item = (Tab, &'static str)> {
        let tabs = [
            (Tab::Songs, text::common::song()),
            (Tab::Comments, text::common::comments()),
            (Tab::Details, text::common::details()),
        ];
        // Other users cannot see the liked songs here, so there are no comments.
        let has_comments = kind != PlaylistKind::Liked;
        (tabs.into_iter()).filter(move |(tab, _)| has_comments || *tab != Tab::Comments)
    }

    fn tab_row(&self, playlist: &Playlist, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let count = self.listing.len(cx);
        let mut row = Tabs::new("tabs", self.tab)
            .items(Self::tabs(playlist.summary.kind))
            .count(Tab::Songs, thousands(count))
            .divider(true)
            .on_change({
                let this = cx.entity();
                move |tab, _, cx| this.update(cx, |this, cx| this.turn_to(tab, cx))
            });
        // Once loaded, the comments have the more accurate count.
        let comments = (self.comments.as_ref())
            .and_then(|comments| comments.read(cx).count())
            .unwrap_or(playlist.comment_count);
        if comments > 0 {
            row = row.count(Tab::Comments, format::count(comments));
        }
        if self.tab == Tab::Songs && count > 0 {
            row = row.tools(self.tools(playlist, cx));
        }
        row
    }

    fn tools(&self, playlist: &Playlist, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let filter = (playlist.summary.kind == PlaylistKind::Liked).then(|| {
            let this = cx.entity();
            let button = Button::new("filter", text::playlist::filter())
                .icon(IconName::Funnel)
                .variant(ButtonVariant::Ghost)
                .small()
                .round();
            Popover::new("filter-panel", button, move |_, _, cx| {
                this.update(cx, |this, cx| this.tag_filter(cx))
            })
        });
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .children(filter)
            .children(self.listing.find_field())
    }

    /// Returns the tag picker. The tags are loaded when it is first opened.
    fn tag_filter(&mut self, cx: &mut Context<Self>) -> Entity<TagPicker> {
        if let Some(filter) = &self.filter {
            return filter.picker.clone();
        }
        let picker = cx.new(|_| TagPicker::new(Vec::new(), usize::MAX));
        cx.subscribe(&picker, |this, _, _: &PickedTags, cx| this.tags_changed(cx))
            .detach();
        let entries = (self.playlist.as_ref()).map(|it| it.entries.clone());
        let entries = entries.unwrap_or_default();
        let id = self.id;
        let groups = cx.new(|cx| {
            let key = move || CacheKey::song_tags(id);
            Asked::new(key, move |it| it.song_tags(entries.clone()), cx)
        });
        cx.subscribe(&groups, |this, groups, _: &Answered, cx| {
            this.tags_came(&groups, cx);
        })
        .detach();
        self.filter = Some(TagFilter {
            picker: picker.clone(),
            groups,
        });
        picker
    }

    fn tags_came(&mut self, groups: &Entity<Asked<Vec<SongTagGroup>>>, cx: &mut Context<Self>) {
        let Some(filter) = &self.filter else {
            return;
        };
        let asked = groups.read(cx);
        let Some(groups) = asked.value() else {
            if let Some(error) = asked.load().error().cloned() {
                self.filter = None;
                toast(cx, words::failed(text::playlist::tags_not_loaded(), &error));
            }
            return;
        };
        let names = groups.iter().map(|group| PickerGroup {
            name: group.name.clone(),
            tags: (group.tags.iter())
                .map(|tag| (tag.name.clone(), Some(tag.songs.len())))
                .collect(),
        });
        let names = names.collect();
        let picker = filter.picker.clone();
        picker.update(cx, |it, cx| it.set_groups(names, cx));
        // Tags from the cached groups may already be selected.
        if !picker.read(cx).picked().is_empty() {
            self.tags_changed(cx);
        }
    }

    /// A song needs at least one selected tag from every group that has any.
    fn tags_changed(&mut self, cx: &mut Context<Self>) {
        let (Some(filter), Some(songs)) = (&self.filter, self.listing.songs()) else {
            return;
        };
        let picked = filter.picker.read(cx).picked();
        let groups = filter.groups.read(cx).value().into_iter().flatten();
        let within = groups.filter_map(|group| {
            let tags = group.tags.iter().filter(|tag| picked.contains(&tag.name));
            let songs: HashSet<SongId> = tags.flat_map(|tag| tag.songs.iter().copied()).collect();
            let is_asked = group.tags.iter().any(|tag| picked.contains(&tag.name));
            is_asked.then(|| Arc::new(songs))
        });
        let within = within.collect();
        songs.update(cx, |songs, cx| songs.keep_within(within, cx));
        cx.notify();
    }

    /// The selected tags, shown above the list.
    fn picked_tags(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let picker = &self.filter.as_ref()?.picker;
        let picked = picker.read(cx).picked().to_vec();
        if picked.is_empty() {
            return None;
        }
        let found = self.listing.songs()?.read(cx).found();
        let theme = cx.theme();
        let text = theme.text;
        let chips = picked.into_iter().map(|tag| {
            let (name, picker) = (SharedString::from(tag.clone()), picker.clone());
            Chip::new(name.clone(), name)
                .chosen(true)
                .removable()
                .on_click(move |_, _, cx| picker.update(cx, |it, cx| it.toggle(&tag, cx)))
        });
        let clear = picker.clone();
        let row = div()
            .pt(px(4.))
            .pb(px(10.))
            .px(px(metrics::GUTTER))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .text_size(theme.text_small)
            .text_color(theme.text_tertiary)
            .children(chips)
            .child(div().ml(px(4.)).child(text::common::songs(found)))
            .child(div().flex_1())
            .child(
                div()
                    .id("clear-tags")
                    .cursor_pointer()
                    .text_color(theme.text_secondary)
                    .hover(move |style| style.text_color(text).underline())
                    .on_click(move |_, _, cx| clear.update(cx, |it, cx| it.clear(cx)))
                    .child(text::playlist::clear_filter()),
            );
        Some(row.into_any_element())
    }

    fn nothing(kind: PlaylistKind) -> Message {
        let home = || {
            Button::new("home", text::common::to_home())
                .on_click(|_, _, cx| navigator::go(Route::Home, cx))
        };
        match kind {
            PlaylistKind::Liked => Message::new(IconName::Heart, text::playlist::no_liked_songs())
                .text(text::playlist::no_liked_songs_hint())
                .action(home()),
            PlaylistKind::Own => Message::new(IconName::ListMusic, text::playlist::empty())
                .text(text::playlist::empty_hint_own())
                .action(home()),
            PlaylistKind::Subscribed | PlaylistKind::Other => {
                Message::new(IconName::ListMusic, text::playlist::empty())
                    .text(text::playlist::empty_hint_other())
            }
        }
    }

    /// The message shown when the playlist could not be loaded.
    fn failure(&self, error: &lapis_model::Error, cx: &mut Context<Self>) -> Message {
        let this = cx.entity().downgrade();
        let retry = move |_: &mut Window, cx: &mut App| {
            let _ = this.update(cx, |this, cx| this.ask_again(cx));
        };
        let gone = Message::new(IconName::ListMusic, text::playlist::gone())
            .text(text::playlist::gone_hint());
        common::trouble(error, gone, retry)
    }

    fn details(
        &self,
        playlist: &Playlist,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let calendar = Calendar::now();
        let summary = &playlist.summary;
        let is_liked = summary.kind == PlaylistKind::Liked;
        let text = (!is_liked).then(|| {
            let text = playlist.description.clone();
            text.map_or_else(
                || text::playlist::no_introduction().into(),
                SharedString::from,
            )
        });
        let tags = playlist.tags.iter().map(|tag| {
            let (name, words) = (SharedString::from(tag.clone()), tag.clone());
            Chip::new(name.clone(), name).on_click(move |_, _, cx| search::go(&words, cx))
        });
        let mut facts = Facts::new(text).tags(tags).dense();
        if let Some(owner) = summary.owner.clone() {
            let picture = account::avatar(&owner, 20., window, cx);
            let id = owner.id;
            let owner = div()
                .id("owner")
                .flex()
                .items_center()
                .gap(px(6.))
                .cursor_pointer()
                .on_click(move |_, _, cx| navigator::go(Route::Person(id), cx))
                .child(picture)
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(SharedString::from(owner.name)),
                );
            facts = facts.fact(text::playlist::creator(), owner);
        }
        facts = facts
            .fact(
                text::playlist::created(),
                calendar.date(playlist.created_at),
            )
            .fact(text::playlist::updated(), calendar.ago(playlist.updated_at));
        if !is_liked {
            let (kept, shared) = (playlist.subscriber_count, playlist.share_count);
            facts = facts
                .fact(
                    text::playlist::saves(),
                    text::playlist::saves_count(format::count(kept)),
                )
                .fact(
                    text::playlist::shares(),
                    text::playlist::shares_count(format::count(shared)),
                );
        }
        let known = self.listing.songs().map(|songs| songs.read(cx).known());
        if let Some(known) = known.filter(|known| known.missing == 0 && known.blocked > 0) {
            let count = text::common::songs(known.blocked);
            facts = facts.fact(text::common::unplayable(), count);
        }
        facts.draw(window, cx)
    }

    /// The line about songs that became unavailable or available again.
    fn changes_notice(
        &self,
        playlist: &Playlist,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        if self.changes.is_empty() {
            return None;
        }
        let (page, source) = (cx.entity(), playback::source(&playlist.summary));
        let songs: Vec<SongId> = self.changes.iter().map(|change| change.song).collect();
        let open = move |_: &mut Window, cx: &mut App| {
            let dialog = cx.new(|cx| ChangesDialog::new(&page, source.clone(), cx));
            dialogs::mount(dialog, cx);
        };
        let dismiss = move |_: &mut Window, cx: &mut App| {
            let changes = services(cx).song_changes.clone();
            changes.update(cx, |changes, cx| changes.dismiss(songs.clone(), cx));
        };
        Some(changes::notice(&self.changes, open, dismiss))
    }

    /// The content of the selected tab.
    fn body(
        &mut self,
        playlist: &Playlist,
        songs: Entity<SongList>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let body = match self.tab {
            Tab::Songs => div()
                .children(self.changes_notice(playlist, cx))
                .children(self.picked_tags(cx))
                .child(songs),
            Tab::Comments => {
                let (thread, room) = (Thread::Playlist(self.id), page_width(window, cx));
                common::comments(&mut self.comments, thread, room, window, cx)
            }
            Tab::Details => {
                let often = (self.often)
                    .get_or_insert_with(|| cx.new(|cx| Often::new(songs, cx)))
                    .clone();
                div().child(self.details(playlist, window, cx)).child(often)
            }
        };
        common::come(body, self.turned, window, cx)
    }
}

/// Whether the playlist belongs to the account, including the liked songs.
fn is_mine(kind: PlaylistKind) -> bool {
    matches!(kind, PlaylistKind::Liked | PlaylistKind::Own)
}

/// The title of the removed song, if it is the only one and its title is known.
fn only(gone: &Gone) -> Option<&SharedString> {
    gone.title.as_ref().filter(|_| gone.songs.len() == 1)
}

impl Page for PlaylistPage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn headline(this: &Entity<Self>, window: &mut Window, cx: &mut App) -> Option<Headline> {
        let summary = this.read(cx).playlist.as_ref()?.summary.clone();
        let size = px(HEADLINE_COVER);
        let cover = artwork::cover(&summary.artwork, summary.id.0, size, window, cx);
        let songs = this.read(cx).listing.songs().cloned();
        let script = scripts::sentence(&summary.title, cx);
        let title = Wording::new(summary.title, script);
        Some(listing::headline(title, cover, songs, cx))
    }

    fn show_playing(this: &Entity<Self>, cx: &mut App) {
        this.update(cx, |this, cx| {
            this.turn_to(Tab::Songs, cx);
            this.listing.show_playing(cx);
        });
    }

    fn show_track(this: &Entity<Self>, track: Track, window: &mut Window, cx: &mut App) {
        this.update(cx, |this, cx| this.show_track(track, window, cx));
    }
}

impl Render for PlaylistPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = PageFrame::new(("playlist", self.id.0), &self.scroll);
        let playlist = self.playlist.clone();
        let page = match (playlist, self.listing.songs().cloned()) {
            (Some(playlist), Some(songs)) => {
                let summary = &playlist.summary;
                let tint = artwork::tint(&summary.artwork, summary.id.0, cx);
                let frame = frame.tint(tint).child(self.header(&playlist, window, cx));
                if songs.read(cx).is_empty() {
                    frame.child(Self::nothing(summary.kind))
                } else {
                    let frame = frame
                        .child(common::section().child(self.tab_row(&playlist, cx)))
                        .child(self.body(&playlist, songs, window, cx));
                    self.listing.frame(frame, window, cx)
                }
            }
            _ => match self.asked.read(cx).load().phase() {
                Phase::Failed(error) => {
                    let error = error.clone();
                    frame.child(self.failure(&error, cx))
                }
                _ => frame
                    .child(PageHeader::loading(window, cx))
                    .child(
                        common::section().child(
                            Tabs::new("tabs", Tab::Songs)
                                .items(Self::tabs(PlaylistKind::Other))
                                .divider(true),
                        ),
                    )
                    .child(TrackTable::new(
                        "pending",
                        PENDING,
                        &self.scroll,
                        |index, _, _| TrackRow::loading(index, index),
                    )),
            },
        };
        ComponentUse::new(&META).tag(page)
    }
}
