//! What one can do with songs wherever they are listed: hear them next, keep
//! them, download them, find out more about them. Every list says and does it
//! the same way.

use std::sync::Arc;

use gpui::App;
use lapis_files::Item;
use lapis_model::{Playability, PodcastId, Song, SongId, Track};
use lapis_player::queue::{Candidate, Source};
use lapis_store::settings::PlayNext;
use lapis_ui::{IconName, Menu, MenuItem, Toast, clipboard, toast};

use crate::data::own_files::blocked;
use crate::services::services;
use crate::shell::account::needs_account;
use crate::shell::navigator;
use crate::shell::route::Route;
use crate::text::{common, song_actions as text};
use crate::{dialogs, words};

/// A song that was picked from a list.
#[derive(Clone)]
pub struct Pick {
    pub track: Track,
    pub song: Arc<Song>,
    /// Of an episode.
    pub podcast: Option<PodcastId>,
}

impl Pick {
    /// Its number in the catalogue, if it is there.
    pub fn id(&self) -> Option<SongId> {
        match self.track {
            Track::Song(id) => (!self.song.is_only_in_cloud()).then_some(id),
            Track::File(_) => (self.song.id.0 != 0).then_some(self.song.id),
            Track::Episode(_) => None,
        }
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

/// What several of them are called and counted in.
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

/// Likes a song or takes it back, and says so.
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

/// What hearing a song next is called: that depends on where the user wants
/// such songs to go.
pub fn next_words(cx: &App) -> (IconName, &'static str) {
    if waits_in_line(cx) {
        (IconName::ListEnd, text::add_to_queue())
    } else {
        (IconName::ListStart, common::play_next())
    }
}

/// Puts songs before the rest of the queue, and says so.
pub fn play_next(picks: &[Pick], source: Source, cx: &mut App) {
    let playable: Vec<_> = picks.iter().filter(|pick| pick.is_playable(cx)).collect();
    let [first, rest @ ..] = &*playable else {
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

/// The same with everything that is in something of this name.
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

/// Downloads songs in the quality the user has chosen, and says how that went.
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

/// The same with anything there is to download. `one` is its title if it is
/// only one, `noun` what several are.
pub fn download_items(items: Vec<Item>, one: Option<Arc<str>>, noun: Noun, cx: &mut App) {
    if items.is_empty() {
        return toast(cx, Toast::new(text::nothing_to_download()));
    }
    let services = services(cx);
    let quality = services.settings.read(cx).downloads.quality;
    let added = services.engine.download(items, quality);
    cx.spawn(async move |cx| {
        let added = added.await;
        cx.update(|cx| toast(cx, downloading(added, one.as_deref(), noun)));
    })
    .detach();
}

fn downloading(
    added: lapis_model::Result<lapis_files::Added>,
    one: Option<&str>,
    noun: Noun,
) -> Toast {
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
        .action(common::see(), |_, cx| navigator::go(Route::Downloads, cx))
}

/// Where something of the catalogue is on the web.
pub fn web_address(kind: &str, id: u64) -> String {
    format!("https://music.163.com/{kind}?id={id}")
}

/// Puts the address of something on the web into the clipboard, for who says so
/// by other means than [`copy_link`].
pub fn put_link(kind: &str, id: u64, cx: &mut App) {
    clipboard::write(web_address(kind, id), cx);
}

/// Puts the address of something on the web into the clipboard.
pub fn copy_link(kind: &str, id: u64, title: &str, cx: &mut App) {
    put_link(kind, id, cx);
    let copied = Toast::new(text::link_copied(title));
    toast(cx, copied.icon(IconName::Link));
}

/// Puts what is in the catalogue of these into a playlist. `why_not` says what
/// is wrong if none is.
pub fn keep_item(picks: &[Pick], why_not: Option<&'static str>, cx: &App) -> MenuItem {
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

/// Greyed out if there is no such page.
fn lead(item: MenuItem, page: Option<Route>) -> MenuItem {
    match page {
        Some(page) => item.on_select(move |_, cx| navigator::go(page, cx)),
        None => item.disabled(true),
    }
}

/// The ways from a song to its album and to who made it.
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

/// Keeping and downloading songs, and where one of them leads to.
pub fn about(menu: Menu, picks: &[Pick], cx: &App) -> Menu {
    let songs: Vec<_> = (picks.iter())
        .filter(|pick| pick.is_playable(cx) && matches!(pick.track, Track::Song(_)))
        .map(|pick| pick.song.clone())
        .collect();
    let menu = menu.item(keep_item(picks, None, cx)).item(
        MenuItem::new(common::download())
            .icon(IconName::Download)
            .disabled(songs.is_empty())
            .on_select(move |_, cx| download(songs.clone(), cx)),
    );
    let [Pick { track, song, .. }] = picks else {
        return menu;
    };
    let menu = match *track {
        Track::Song(id) => {
            let title = song.title.clone();
            menu.item(
                MenuItem::new(common::copy_link())
                    .icon(IconName::Link)
                    .on_select(move |_, cx| copy_link("song", id.0, &title, cx)),
            )
        }
        _ => menu,
    };
    leads(menu.separator(), song)
}

/// The menu of one song or of several. `play` starts them.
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
    let menu = menu.item({
        let picks = picks.clone();
        next.on_select(move |_, cx| play_next(&picks, source.clone(), cx))
    });
    about(menu.separator(), &picks, cx)
}
