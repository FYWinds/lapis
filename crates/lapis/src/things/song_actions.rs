//! Actions for songs, wherever they are listed: play next, save, download, open
//! the album or artist. Wording and behavior are the same in every list.

use std::sync::Arc;

use gpui::App;
use lapis_files::Item;
use lapis_model::{Playability, PlaylistId, PodcastId, Song, SongId, Track};
use lapis_player::queue::{Candidate, Source};
use lapis_store::settings::PlayNext;
use lapis_ui::{IconName, ItemBuilder, Menu, MenuItem, OnDisk, Toast, clipboard, toast};

use crate::data::own_files::{blocked, on_disk};
use crate::engine::OwnFile;
use crate::messages::share::{self, Parcel};
use crate::services::services;
use crate::shell::account::needs_account;
use crate::shell::navigator;
use crate::shell::route::Route;
use crate::text::{common, song_actions as text, versions as versions_text};
use crate::things::versions;
use crate::{dialogs, player, words};

/// A track selected from a list.
#[derive(Clone)]
pub struct Pick {
    pub track: Track,
    pub song: Arc<Song>,
    /// Set for episodes.
    pub podcast: Option<PodcastId>,
}

/// A song from the catalog.
impl From<Arc<Song>> for Pick {
    fn from(song: Arc<Song>) -> Self {
        Self {
            track: Track::Song(song.id),
            song,
            podcast: None,
        }
    }
}

impl Pick {
    /// The song's ID in the catalog, if it is there.
    pub fn id(&self) -> Option<SongId> {
        catalog_id(self.track, &self.song)
    }

    pub fn candidate(&self) -> Candidate {
        Candidate {
            track: self.track,
            podcast: self.podcast,
            ..Candidate::from(&*self.song)
        }
    }

    pub fn is_playable(&self, cx: &App) -> bool {
        blocked(self.track, &self.song, cx).is_none()
    }
}

/// The ID of a track in the catalog, if it is there.
pub fn catalog_id(track: Track, song: &Song) -> Option<SongId> {
    match track {
        Track::Song(id) => (!song.is_only_in_cloud()).then_some(id),
        Track::File(_) => (song.id.0 != 0).then_some(song.id),
        Track::Episode(_) => None,
    }
}

/// What several items are called in messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Noun {
    Songs,
    Episodes,
}

pub fn liked_words(liked: bool) -> &'static str {
    if liked {
        text::liked()
    } else {
        text::unliked()
    }
}

/// Likes or unlikes a song, and shows a toast.
pub fn like(song: SongId, liked: bool, cx: &mut App) {
    let library = services(cx).library.clone();
    library.update(cx, |library, cx| library.set_liked(song, liked, cx));
    let icon = if liked {
        IconName::HeartFilled
    } else {
        IconName::Heart
    };
    toast(cx, Toast::new(liked_words(liked)).icon(icon));
}

fn waits_in_line(cx: &App) -> bool {
    services(cx).settings.read(cx).playback.play_next == PlayNext::Line
}

/// The icon and label of the "play next" action. They depend on where the user's
/// settings add such songs to the queue.
pub fn next_words(cx: &App) -> (IconName, &'static str) {
    if waits_in_line(cx) {
        (IconName::ListEnd, text::add_to_queue())
    } else {
        (IconName::ListStart, common::play_next())
    }
}

/// Adds songs to the queue where the user's settings say, and shows a toast. If
/// none of them can be played, the toast says why the first one cannot.
pub fn play_next(picks: &[Pick], source: Source, cx: &mut App) {
    let playable: Vec<_> = picks.iter().filter(|pick| pick.is_playable(cx)).collect();
    let [first, rest @ ..] = &*playable else {
        let why = (picks.first()).and_then(|pick| blocked(pick.track, &pick.song, cx));
        if let Some(why) = why {
            toast(cx, Toast::new(words::blocked(why)).icon(IconName::Ban));
        }
        return;
    };
    let line = waits_in_line(cx);
    let is_episode = |pick: &&Pick| matches!(pick.track, Track::Episode(_));
    let noun = if playable.iter().all(is_episode) {
        Noun::Episodes
    } else {
        Noun::Songs
    };
    let said = match (rest.len() + 1, noun, line) {
        (1, _, true) => text::queued(&first.song.title),
        (1, _, false) => text::next(&first.song.title),
        (count, Noun::Songs, true) => text::queued_songs(count),
        (count, Noun::Songs, false) => text::next_songs(count),
        (count, Noun::Episodes, true) => text::queued_episodes(count),
        (count, Noun::Episodes, false) => text::next_episodes(count),
    };
    let candidates: Vec<_> = playable.iter().map(|pick| pick.candidate()).collect();
    services(cx).engine.player().play_next(candidates, source);
    let icon = next_words(cx).0;
    toast(cx, Toast::new(said).icon(icon));
}

/// Same as [`play_next`], for all tracks of the item called `title`.
pub fn line_up(title: &str, list: Vec<Candidate>, source: Source, cx: &mut App) {
    let blocked = |it: &Candidate| {
        let is_blocked = matches!(it.play, Some(Playability::Blocked(_)));
        is_blocked && services(cx).engine.file_of(it.track).is_none()
    };
    if list.iter().all(blocked) {
        return toast(cx, Toast::new(text::nothing_plays()));
    }
    services(cx).engine.player().play_next(list, source);
    let said = if waits_in_line(cx) {
        text::queued_list(title)
    } else {
        text::next_list(title)
    };
    let icon = next_words(cx).0;
    toast(cx, Toast::new(said).icon(icon));
}

/// Downloads songs in the quality set by the user, and shows the result.
pub fn download(songs: Vec<Arc<Song>>, cx: &mut App) {
    let Some(first) = songs.first() else {
        return;
    };
    let one = (songs.len() == 1).then(|| first.title.clone());
    let items = songs
        .iter()
        .map(|song| Item::Song((**song).clone()))
        .collect();
    download_items(items, one, Noun::Songs, cx);
}

/// Downloads any kind of item. `one` is the title if there is only one, `noun` is
/// what several are called.
pub fn download_items(items: Vec<Item>, one: Option<Arc<str>>, noun: Noun, cx: &mut App) {
    if items.is_empty() {
        return toast(cx, Toast::new(text::nothing_to_download()));
    }
    let services = services(cx);
    let quality = services.settings.read(cx).downloads.quality;
    let first = items.first().map(Item::track);
    let added = services.engine.download(items, quality);
    cx.spawn(async move |cx| {
        let added = added.await;
        cx.update(|cx| toast(cx, downloading(added, one.as_deref(), first, noun)));
    })
    .detach();
}

fn downloading(
    added: lapis_model::Result<lapis_files::Added>,
    one: Option<&str>,
    first: Option<Track>,
    noun: Noun,
) -> Toast {
    let is_one = one.is_some();
    let is_there = matches!(&added, Ok(added) if added.jobs.is_empty() && added.coming == 0);
    let toast = match (added, one) {
        (Err(error), _) => {
            return words::failed(text::download_failed(), &error);
        }
        (Ok(added), title) if added.jobs.is_empty() => match (title, noun, added.coming) {
            (Some(title), _, 0) => Toast::new(text::one_there(title)),
            (Some(title), _, _) => Toast::new(text::one_coming(title)),
            (None, Noun::Songs, 0) => Toast::new(text::all_songs_there()),
            (None, Noun::Songs, _) => Toast::new(text::all_songs_coming()),
            (None, Noun::Episodes, 0) => Toast::new(text::all_episodes_there()),
            (None, Noun::Episodes, _) => Toast::new(text::all_episodes_coming()),
        },
        (Ok(_), Some(title)) => Toast::new(text::download_started(title)),
        (Ok(added), None) => {
            let toast = Toast::new(match noun {
                Noun::Songs => text::downloading_songs(added.jobs.len()),
                Noun::Episodes => text::downloading_episodes(added.jobs.len()),
            });
            match (added.already + added.coming, noun, added.coming) {
                (0, _, _) => toast,
                (there, Noun::Songs, 0) => toast.description(text::some_songs_there(there)),
                (there, Noun::Songs, _) => toast.description(text::some_songs_coming(there)),
                (there, Noun::Episodes, 0) => toast.description(text::some_episodes_there(there)),
                (there, Noun::Episodes, _) => toast.description(text::some_episodes_coming(there)),
            }
        }
    };
    toast
        .icon(IconName::Download)
        .action(common::see(), move |_, cx| match first {
            // It may have finished since.
            Some(track) if is_there || is_one => see_file(track, cx),
            _ => navigator::go(Route::Downloads, cx),
        })
}

/// Shows the file of a track in the downloads or in the local music. Without a
/// file, shows the downloads, where it may be in progress.
pub fn see_file(track: Track, cx: &mut App) {
    player::leave(cx);
    match (track, services(cx).engine.file_of(track)) {
        (_, Some(OwnFile::Download(_))) => navigator::show_track(Route::Downloads, track, cx),
        (_, Some(OwnFile::Library(song))) => {
            navigator::show_track(Route::Local, Track::File(song.id), cx);
        }
        (Track::File(_), None) => navigator::show_track(Route::Local, track, cx),
        (Track::Song(_) | Track::Episode(_), None) => navigator::go(Route::Downloads, cx),
    }
}

/// The menu item that shows the file of a track. `None` if there is no file.
pub fn see_file_item(track: Track, cx: &App) -> Option<MenuItem> {
    let is_download = match track {
        Track::File(_) => false,
        _ => on_disk(track, cx)? == OnDisk::Downloaded,
    };
    let item = if is_download {
        MenuItem::new(text::see_download()).icon(IconName::Download)
    } else {
        MenuItem::new(text::see_file()).icon(IconName::HardDrive)
    };
    Some(item.on_select(move |_, cx| see_file(track, cx)))
}

/// The web address of an item in the catalog.
pub fn web_address(kind: &str, id: u64) -> String {
    format!("https://music.163.com/{kind}?id={id}")
}

/// Copies an item's web address to the clipboard without a toast, for callers
/// that confirm it in another way than [`copy_link`].
pub fn put_link(kind: &str, id: u64, cx: &mut App) {
    clipboard::write(web_address(kind, id), cx);
}

/// Copies an item's web address to the clipboard, and shows a toast.
pub fn copy_link(kind: &str, id: u64, title: &str, cx: &mut App) {
    put_link(kind, id, cx);
    let copied = Toast::new(text::link_copied(title));
    toast(cx, copied.icon(IconName::Link));
}

/// The menu item that copies a name, such as the title of a song. `label` says
/// what kind of name it is.
pub fn copy_name(label: &'static str, name: &Arc<str>) -> MenuItem {
    let name = name.clone();
    let item = MenuItem::new(label).icon(IconName::Copy);
    item.on_select(move |_, cx| {
        clipboard::write(&*name, cx);
        toast(
            cx,
            Toast::new(text::name_copied(&name)).icon(IconName::Copy),
        );
    })
}

/// [`copy_name`] for the context menu around a name.
pub fn copying(label: &'static str, name: &Arc<str>) -> ItemBuilder {
    let name = name.clone();
    std::rc::Rc::new(move |_, _| copy_name(label, &name))
}

/// The menu item that saves songs to a playlist, which only works for those in
/// the catalog. `why_not` is the hint shown if there are none.
fn keep_item(picks: &[Pick], why_not: Option<&'static str>, cx: &App) -> MenuItem {
    let ids: Vec<SongId> = picks.iter().filter_map(Pick::id).collect();
    let keep = MenuItem::new(common::save_to_playlist()).icon(IconName::ListPlus);
    if ids.is_empty() {
        let keep = keep.disabled(true);
        return match why_not {
            Some(why) => keep.hint(why),
            None => keep,
        };
    }
    needs_account(keep, cx).on_select(move |_, cx| dialogs::collect(ids.clone(), cx))
}

/// The menu item that lists the user's playlists with this song. `see` opens one
/// of them. `None` if no playlist contains it.
pub fn playlists_item(
    song: SongId,
    see: impl Fn(PlaylistId, &mut App) + Clone + 'static,
    cx: &App,
) -> Option<MenuItem> {
    let library = services(cx).library.clone();
    // Not during this call, because a menu cannot change anything while it is
    // built.
    cx.spawn(async move |cx| {
        library.update(cx, |library, cx| library.look_over_contents(cx));
    })
    .detach();
    let mut playlists = services(cx)
        .library
        .read(cx)
        .playlists_with(song)
        .peekable();
    playlists.peek()?;
    let menu = playlists.fold(Menu::new(), |menu, playlist| {
        let (id, see) = (playlist.id, see.clone());
        let item = MenuItem::new(playlist.title.clone());
        menu.item(item.on_select(move |_, cx| see(id, cx)))
    });
    let item = MenuItem::new(text::in_playlists()).icon(IconName::ListMusic);
    Some(item.submenu(menu))
}

/// Adds the items that save songs to playlists and, for a single song, show the
/// playlists it is in. `why_not` is passed to [`keep_item`].
pub fn keep_items(menu: Menu, picks: &[Pick], why_not: Option<&'static str>, cx: &App) -> Menu {
    let song = match picks {
        [one] => one.id(),
        _ => None,
    };
    let playlists = song.and_then(|song| {
        let see = move |id, cx: &mut App| {
            player::leave(cx);
            navigator::show_track(Route::Playlist(id), Track::Song(song), cx);
        };
        playlists_item(song, see, cx)
    });
    let menu = menu.item(keep_item(picks, why_not, cx));
    playlists.into_iter().fold(menu, Menu::item)
}

/// Opens `page` when selected, or is disabled if there is no such page.
fn lead(item: MenuItem, page: Option<Route>) -> MenuItem {
    match page {
        Some(page) => item.on_select(move |_, cx| navigator::go(page, cx)),
        None => item.disabled(true),
    }
}

/// Adds the items that open the song's album and artists.
pub fn leads(menu: Menu, song: &Song) -> Menu {
    let album = MenuItem::new(text::see_album()).icon(IconName::Album);
    let menu = menu.item(lead(album, song.album.id.map(Route::Album)));
    let artist = MenuItem::new(text::see_artist()).icon(IconName::MicVocal);
    menu.item(match &*song.artists {
        [] => lead(artist, None),
        [one] => lead(artist, one.id.map(Route::Artist)),
        many => artist.submenu(many.iter().fold(Menu::new(), |list, artist| {
            let item = MenuItem::new(artist.name.clone());
            list.item(lead(item, artist.id.map(Route::Artist)))
        })),
    })
}

/// Adds the items that save and download songs and, for a single song, the ones
/// that show its file if there is one, copy its link and title and open its album and artists.
pub fn about(menu: Menu, picks: &[Pick], cx: &App) -> Menu {
    let songs: Vec<_> = (picks.iter())
        .filter(|pick| pick.is_playable(cx) && matches!(pick.track, Track::Song(_)))
        .map(|pick| pick.song.clone())
        .collect();
    let see = match picks {
        [one] => see_file_item(one.track, cx),
        _ => None,
    };
    let menu = keep_items(menu, picks, None, cx).item(see.unwrap_or_else(|| {
        MenuItem::new(common::download())
            .icon(IconName::Download)
            .disabled(songs.is_empty())
            .on_select(move |_, cx| download(songs.clone(), cx))
    }));
    let [Pick { track, song, .. }] = picks else {
        return menu;
    };
    let menu = match *track {
        Track::Song(id) => {
            let title = song.title.clone();
            let menu = if song.is_only_in_cloud() {
                menu
            } else {
                menu.item(share::item(Parcel::song(song, cx), cx))
            };
            menu.item(
                MenuItem::new(common::copy_link())
                    .icon(IconName::Link)
                    .on_select(move |_, cx| copy_link("song", id.0, &title, cx)),
            )
        }
        _ => menu,
    };
    let menu = match track {
        Track::Episode(_) => menu,
        Track::Song(_) | Track::File(_) => menu
            .item(copy_name(common::copy_title(), &song.title))
            .room(),
    };
    let menu = menu.separator();
    let menu = match picks[0].id() {
        Some(id) => menu.item(
            MenuItem::new(text::see_wiki())
                .icon(IconName::BookOpen)
                .on_select(move |_, cx| navigator::go(Route::Song(id), cx)),
        ),
        None => menu,
    };
    leads(menu, song)
}

/// The menu of one or more songs. `play` starts them.
pub fn menu(picks: Vec<Pick>, source: Source, play: impl Fn(&mut App) + 'static, cx: &App) -> Menu {
    let blocked = !picks.iter().any(|pick| pick.is_playable(cx));
    let (icon, label) = next_words(cx);
    let menu = Menu::new().item(
        MenuItem::new(common::play())
            .icon(IconName::Play)
            .disabled(blocked)
            .on_select(move |_, cx| play(cx)),
    );
    let next = MenuItem::new(label).icon(icon).disabled(blocked);
    let origin = source.origin;
    let menu = menu.item({
        let picks = picks.clone();
        next.on_select(move |_, cx| play_next(&picks, source.clone(), cx))
    });
    let menu = match &*picks {
        [one] if blocked && one.id().is_some() => {
            let song = one.song.clone();
            menu.item(
                MenuItem::new(versions_text::find())
                    .icon(IconName::Search)
                    .on_select(move |_, cx| versions::find((&*song).into(), origin, cx)),
            )
        }
        _ => menu,
    };
    about(menu.separator(), &picks, cx)
}
