//! The albums, the artists and the folders of the music on this machine: cards
//! that play what is here, and lead to it.

use std::path::Path;
use std::sync::Arc;

use gpui::{AnyElement, App, Pixels, SharedString, Window, prelude::*};
use lapis_files::{Group, LocalSong};
use lapis_model::{Artwork, LocalPart, Origin, PlayMode, Scene};
use lapis_player::queue::{Candidate, Source};
use lapis_ui::{Card, CardShape, IconName, Menu, MenuItem, Wording};

use super::name_of;
use super::shelf::shelf;
use crate::data::artwork;
use crate::data::scripts;
use crate::services::services;
use crate::shell::navigator;
use crate::shell::route::Route;
use crate::text::{common, files_downloads, files_local};
use crate::things::song_actions;

/// A number for a key, the same in every run.
pub fn key_of(key: &str) -> u64 {
    key.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupKind {
    Album,
    Artist,
}

impl GroupKind {
    fn part(self, group: &Group) -> LocalPart {
        match self {
            Self::Album => LocalPart::Album(key_of(&group.key)),
            Self::Artist => LocalPart::Artist(key_of(&group.key)),
        }
    }

    /// The same for showing it.
    pub fn name(self, group: &Group, cx: &App) -> Wording {
        let script = match self {
            Self::Album => scripts::pair(&group.name, &group.artist, cx).title,
            Self::Artist => scripts::name(&group.name, cx),
        };
        Wording::new(self.title(group), script)
    }

    pub fn title(self, group: &Group) -> SharedString {
        match self {
            _ if !group.name.is_empty() => group.name.clone().into(),
            Self::Album => files_local::unknown_album().into(),
            Self::Artist => files_local::unknown_artist().into(),
        }
    }
}

/// Where songs are played from that are on this machine.
fn source(origin: Origin, name: impl Into<Arc<str>>) -> Source {
    Source {
        origin,
        name: name.into(),
        scene: Scene::Elsewhere,
    }
}

pub fn local_source() -> Source {
    source(Origin::Local, common::local_music())
}

pub fn downloads_source() -> Source {
    source(Origin::Downloads, files_downloads::title())
}

pub fn part_source(part: LocalPart, title: &SharedString) -> Source {
    source(Origin::LocalPart(part), title.as_str())
}

/// The page of a group in the catalogue.
pub fn page_of(origin: Origin) -> Option<Route> {
    match origin {
        Origin::Album(id) => Some(Route::Album(id)),
        Origin::Artist(id) => Some(Route::Artist(id)),
        _ => None,
    }
}

fn candidates(songs: &[Arc<LocalSong>], cx: &mut App) -> Vec<Candidate> {
    let entries = shelf(cx).read(cx).entries_of(songs);
    let candidate = |entry: &crate::song_list::Entry| {
        Some(Candidate {
            track: entry.track,
            ..Candidate::from(&**entry.song.as_ref()?)
        })
    };
    entries.iter().filter_map(candidate).collect()
}

/// Plays them, or pauses and goes on if they are what plays.
pub fn toggle(songs: &[Arc<LocalSong>], source: Source, cx: &mut App) {
    let playback = services(cx).playback.clone();
    if playback.read(cx).plays_from(source.origin).is_some() {
        return playback.read(cx).toggle(cx);
    }
    play_anew(songs, source, false, cx);
}

pub fn play_anew(songs: &[Arc<LocalSong>], source: Source, shuffled: bool, cx: &mut App) {
    let list = candidates(songs, cx);
    let playback = services(cx).playback.clone();
    playback.update(cx, |playback, cx| {
        if shuffled {
            playback.choose_mode(PlayMode::Shuffle, cx);
        }
        playback.play_list(list, None, source, cx);
    });
}

fn menu(kind: GroupKind, group: &Group, cx: &App) -> Menu {
    let title = kind.title(group);
    let source = part_source(kind.part(group), &title);
    let play = |shuffled: bool| {
        let (songs, source) = (group.songs.clone(), source.clone());
        move |_: &mut Window, cx: &mut App| play_anew(&songs, source.clone(), shuffled, cx)
    };
    let (icon, label) = song_actions::next_words(cx);
    let next = {
        let (songs, source) = (group.songs.clone(), source.clone());
        move |_: &mut Window, cx: &mut App| {
            let list = candidates(&songs, cx);
            song_actions::line_up(&title, list, source.clone(), cx);
        }
    };
    let menu = Menu::new()
        .item(
            MenuItem::new(common::play())
                .icon(IconName::Play)
                .on_select(play(false)),
        )
        .item(
            MenuItem::new(common::shuffle())
                .icon(IconName::Shuffle)
                .on_select(play(true)),
        )
        .item(MenuItem::new(label).icon(icon).on_select(next))
        .separator();
    let menu = match group.page.and_then(page_of) {
        Some(route) => {
            let (icon, label) = match kind {
                GroupKind::Album => (IconName::Album, files_local::see_whole_album()),
                GroupKind::Artist => (IconName::MicVocal, files_local::see_artist()),
            };
            menu.item(
                MenuItem::new(label)
                    .icon(icon)
                    .on_select(move |_, cx| navigator::go(route, cx)),
            )
        }
        None => menu,
    };
    let Some(first) = group.songs.first() else {
        return menu;
    };
    let path = first.path.clone();
    menu.item(
        MenuItem::new(common::show_in_folder())
            .icon(IconName::FolderOpen)
            .on_select(move |_, cx| crate::app::outside::reveal(&path, cx)),
    )
}

/// The picture of the first song, and what colours it if it has none.
pub fn picture(songs: &[Arc<LocalSong>]) -> (Artwork, u64) {
    let Some(song) = songs.first() else {
        return (Artwork::None, 0);
    };
    let album = song.song().album;
    (album.artwork.clone(), artwork::seed(&album))
}

/// An album or an artist among many.
pub fn card(
    kind: GroupKind,
    group: &Group,
    width: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let shape = match kind {
        GroupKind::Album => CardShape::Square,
        GroupKind::Artist => CardShape::Round,
    };
    let title = kind.title(group);
    let count = common::songs(group.songs.len());
    let details = match kind {
        GroupKind::Album if group.artist.is_empty() => {
            format!("{} · {count}", files_local::unknown_artist())
        }
        GroupKind::Album => format!("{} · {count}", group.artist),
        GroupKind::Artist => count,
    };
    let (artwork, seed) = picture(&group.songs);
    let side = Card::cover_size(shape, width);
    let cover = artwork::cover(&artwork, seed, side, window, cx);
    let part = kind.part(group);
    let (songs, source) = (group.songs.clone(), part_source(part, &title));
    let name = kind.name(group, cx);
    let group = group.clone();
    Card::new(("group", key_of(&group.key)), shape, width, name)
        .cover(cover)
        .details(details)
        .playing(services(cx).playback.read(cx).plays_from(source.origin))
        .on_open(move |_, _, cx| navigator::go(Route::LocalPart(part), cx))
        .on_play(move |_, _, cx| toggle(&songs, source.clone(), cx))
        .menu(move |_, cx| menu(kind, &group, cx))
        .into_any_element()
}

/// What a page about one of them shows.
pub struct Opened {
    pub title: Wording,
    pub songs: Arc<[Arc<LocalSong>]>,
    /// Its page in the catalogue.
    pub page: Option<Origin>,
    pub artist: SharedString,
    pub path: Option<Arc<Path>>,
}

/// `None`: there is nothing left of it.
pub fn opened(part: LocalPart, cx: &mut App) -> Option<Opened> {
    let state = shelf(cx).read(cx).local().clone();
    let of = |kind: GroupKind, groups: Arc<[Group]>, key: u64, cx: &App| {
        let group = groups.iter().find(|group| key_of(&group.key) == key)?;
        Some(Opened {
            title: kind.name(group, cx),
            songs: group.songs.clone(),
            page: group.page,
            artist: group.artist.clone().into(),
            path: None,
        })
    };
    match part {
        LocalPart::Album(key) => of(GroupKind::Album, state.songs.albums(), key, cx),
        LocalPart::Artist(key) => of(GroupKind::Artist, state.songs.artists(), key, cx),
        LocalPart::Folder(id) => {
            let folder = state.folders.iter().find(|folder| folder.id == id)?;
            let mut songs = state.songs.of_folder(id);
            songs.reverse();
            Some(Opened {
                title: name_of(&folder.path).into(),
                songs: songs.into(),
                page: None,
                artist: SharedString::default(),
                path: Some(folder.path.clone()),
            })
        }
    }
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use gpui::TestAppContext;
    use lapis_model::SongId;

    use super::*;
    use crate::made_up;

    #[gpui::test]
    fn albums_of_the_same_name_are_told_apart(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let (one, other) = (LocalPart::Album(1), LocalPart::Album(2));
        cx.update(|cx| {
            let songs = lapis_fixtures::picks(SongId(100_321), 2).songs;
            let list: Vec<_> = songs.iter().map(Candidate::from).collect();
            let playback = services(cx).playback.clone();
            playback.update(cx, |playback, cx| {
                playback.play_list(list, None, part_source(one, &"Best of".into()), cx);
            });
        });
        let playing = |part, cx: &App| {
            services(cx)
                .playback
                .read(cx)
                .plays_from(Origin::LocalPart(part))
        };
        made_up::until(cx, "the song", |cx| playing(one, cx) == Some(true));
        assert_eq!(cx.read(|cx| playing(other, cx)), None);
    }
}
