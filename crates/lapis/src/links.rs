//! Web addresses of songs and other items of the music service.

use std::sync::Arc;

use gpui::App;
use lapis_model::{
    AlbumId, ArtistId, EpisodeId, Origin, PlaylistId, PodcastId, Scene, Song, SongId, Track, UserId,
};
use lapis_player::queue::Source;
use lapis_ui::{Toast, toast};

use crate::services::services;
use crate::shell::route::Route;
use crate::text::search as text;
use crate::things::song_actions::Pick;
use crate::words;

const HOST: &str = "music.163.com";
/// Shorter numbers are rarely meant as the ID of a song.
const SHORTEST_ID: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    /// Songs have no page of their own.
    Song(SongId),
    Page(Route),
}

impl Link {
    /// Finds the first address in a text. Shared links often have words around
    /// them.
    pub fn find(text: &str) -> Option<Self> {
        let after = text
            .match_indices(HOST)
            .map(|(at, _)| &text[at + HOST.len()..]);
        after.filter_map(Self::of_path).next()
    }

    /// `path` is everything after the host, such as `/#/song?id=1&userid=2`,
    /// `/m/song?id=1` or `/song/1/`.
    fn of_path(path: &str) -> Option<Self> {
        let is_part = |it: char| it.is_ascii_graphic();
        let end = path.find(|it| !is_part(it)).unwrap_or(path.len());
        let path = path[..end].trim_start_matches(['/', '#']);
        let path = path.strip_prefix("m/").unwrap_or(path);
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        let mut parts = path.split('/');
        let kind = parts.next()?;
        let queried = query.split('&').find_map(|pair| pair.strip_prefix("id="));
        let id = leading_number(queried.or_else(|| parts.next())?)?;
        Self::new(
            if path == "discover/toplist" {
                "toplist"
            } else {
                kind
            },
            id,
        )
    }

    /// `kind` is what the service calls the item in its addresses.
    pub fn new(kind: &str, id: u64) -> Option<Self> {
        Some(Self::Page(match kind {
            "song" => return Some(Self::Song(SongId(id))),
            "playlist" => Route::Playlist(PlaylistId(id)),
            "toplist" => Route::Chart(PlaylistId(id)),
            "album" => Route::Album(AlbumId(id)),
            "artist" => Route::Artist(ArtistId(id)),
            "djradio" | "radio" => Route::Podcast(PodcastId(id)),
            "program" | "dj" => Route::Episode(EpisodeId(id)),
            "user" | "home" => Route::Person(UserId(id)),
            _ => return None,
        }))
    }
}

/// The song whose ID the user may have typed.
pub fn typed_id(text: &str) -> Option<SongId> {
    let is_id = text.len() >= SHORTEST_ID && text.bytes().all(|it| it.is_ascii_digit());
    is_id.then(|| text.parse().ok().map(SongId)).flatten()
}

fn leading_number(text: &str) -> Option<u64> {
    let end = text.find(|it: char| !it.is_ascii_digit());
    text[..end.unwrap_or(text.len())].parse().ok()
}

/// Plays a song now and then continues with the queue.
pub fn play(song: Arc<Song>, cx: &mut App) {
    let track = Track::Song(song.id);
    let playback = services(cx).playback.read(cx);
    if playback.track() == Some(track) {
        if playback.plays(track) == Some(false) {
            playback.toggle(cx);
        }
        return;
    }
    let pick = Pick {
        track,
        song: song.clone(),
        podcast: None,
    };
    let source = Source {
        origin: Origin::Other,
        name: text::link().into(),
        scene: Scene::Elsewhere,
    };
    let songs = services(cx).songs.clone();
    songs.update(cx, |songs, cx| songs.add([song], cx));
    if let Err(why) = services(cx)
        .engine
        .player()
        .cut_in(pick.candidate(), source)
    {
        toast(cx, Toast::new(words::refused(why)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_found_in_all_their_forms() {
        let song = Some(Link::Song(SongId(2735561038)));
        for text in [
            "https://music.163.com/song?id=2735561038&uct2=U2FsdGVkX1+i8/I=",
            "https://music.163.com/#/song?id=2735561038",
            "http://music.163.com/song/2735561038/?userid=1",
            "https://y.music.163.com/m/song?userid=1&id=2735561038",
            "分享单曲《示例》：https://music.163.com/song?id=2735561038（来自@示例）",
            "https://music.163.com/ https://music.163.com/song?id=2735561038",
        ] {
            assert_eq!(Link::find(text), song, "{text}");
        }
        let page = |text| Link::find(&format!("https://music.163.com/{text}"));
        let to = |route| Some(Link::Page(route));
        assert_eq!(page("#/playlist?id=7"), to(Route::Playlist(PlaylistId(7))));
        assert_eq!(
            page("#/discover/toplist?id=7"),
            to(Route::Chart(PlaylistId(7)))
        );
        assert_eq!(page("#/user/home?id=7"), to(Route::Person(UserId(7))));
        assert_eq!(page("dj?id=7"), to(Route::Episode(EpisodeId(7))));
        assert_eq!(page("album/7"), to(Route::Album(AlbumId(7))));
        for other in [
            "",
            "#/discover",
            "song",
            "song?id=",
            "mv?id=7",
            "song?id=99999999999999999999",
        ] {
            assert_eq!(page(other), None, "{other}");
        }
    }

    #[test]
    fn only_long_numbers_may_be_ids() {
        assert_eq!(typed_id("2735561038"), Some(SongId(2735561038)));
        for other in ["1989", "", "12345a", "１２３４５", "99999999999999999999"] {
            assert_eq!(typed_id(other), None, "{other}");
        }
    }
}
