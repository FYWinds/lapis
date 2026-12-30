//! Web addresses of songs and other items of the music service.

use std::sync::Arc;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use gpui::{App, Global};
use lapis_model::{
    AlbumId, Answer, ArtistId, Artwork, Episode, EpisodeId, Origin, Playability, PlaylistId,
    PodcastId, Scene, Song, SongId, Track, UserId,
};
use lapis_player::queue::{Candidate, Source};
use lapis_ui::{Toast, toast};
use serde::Deserialize;

use crate::services::{Services, services};
use crate::shell::{navigator, route::Route};
use crate::text::{search as text, things as things_text};
use crate::things::song_actions::Pick;
use crate::things::{self, Kind, Summary, Thing, episodes};
use crate::words;

const HOST: &str = "music.163.com";
/// The website opens addresses with this scheme to pass something on to the
/// desktop client.
pub const SCHEME: &str = "orpheus";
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

    /// A web address, or one of the official client that names an item, such as
    /// `orpheus://album/1`.
    fn of_address(address: &str) -> Option<Self> {
        match address.split_once("://") {
            Some((scheme, path)) if scheme.eq_ignore_ascii_case(SCHEME) => {
                Self::of_path(path).or_else(|| passed_on(address))
            }
            _ => Self::find(address),
        }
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

/// Where a card in a message leads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Item(Link),
    /// The address of a web page.
    Web(Arc<str>),
}

impl Target {
    /// Chooses from the addresses of a card, best first. Items that lapis can
    /// show itself take precedence over web pages.
    pub fn of(addresses: &[Arc<str>]) -> Option<Self> {
        let item = addresses
            .iter()
            .find_map(|address| Link::of_address(address));
        let is_web = |address: &&Arc<str>| {
            let scheme = address.split_once("://").map(|(scheme, _)| scheme);
            scheme.is_some_and(|it| {
                it.eq_ignore_ascii_case("https") || it.eq_ignore_ascii_case("http")
            })
        };
        let web = || addresses.iter().find(is_web).cloned();
        item.map(Self::Item).or_else(|| web().map(Self::Web))
    }
}

/// What follows [`SCHEME`], as JSON in base64. There is also a command, which is
/// always to play.
#[derive(Deserialize)]
struct PassedOn {
    #[serde(rename = "type")]
    kind: String,
    id: String,
}

/// Reads an address that the website has opened.
pub fn passed_on(address: &str) -> Option<Link> {
    let (scheme, data) = address.split_once("://")?;
    if !scheme.eq_ignore_ascii_case(SCHEME) {
        return None;
    }
    // Windows may add a slash.
    let data = STANDARD.decode(data.trim_end_matches('/')).ok()?;
    let PassedOn { kind, id } = serde_json::from_slice(&data).ok()?;
    Link::new(&kind, id.parse().ok()?)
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

/// A link to open once the program has started.
struct Waiting(Link);

impl Global for Waiting {}

/// Opens a link from the website and plays what it leads to. Lists replace the
/// queue, as when they are played in lapis.
pub fn open(link: Link, cx: &mut App) {
    if !cx.has_global::<Services>() {
        return cx.set_global(Waiting(link));
    }
    let route = match link {
        Link::Song(id) => {
            return play_song(id, cx);
        }
        Link::Page(route) => route,
    };
    navigator::go(route, cx);
    if let Route::Episode(id) = route {
        return play_episode_with(id, cx);
    }
    let Some(kind) = Kind::of(route) else {
        return;
    };
    let thing = Thing {
        kind,
        title: "".into(),
        artwork: Artwork::None,
        summary: Summary::Unknown,
    };
    // Unlike the button of a list, this never pauses it.
    if kind.playing(cx) != Some(true) {
        things::play(&thing, cx);
    }
}

/// Loads a song and plays it now, before the rest of the queue.
pub fn play_song(id: SongId, cx: &mut App) {
    play_loaded(song(id, cx), play, text::link_not_opened(), cx);
}

/// Like [`play_song`], for a song that is not from a link.
pub fn play_song_from(id: SongId, source: Source, cx: &mut App) {
    let play = move |song, cx: &mut App| play_from(&Pick::from(song), source, cx);
    play_loaded(song(id, cx), play, things_text::play_failed(), cx);
}

/// Like [`play_song`], for an episode.
pub fn play_episode_with(id: EpisodeId, cx: &mut App) {
    let episode = services(cx).ask(|it| it.episode(id));
    let episode = async move { episode.await.map(Some) };
    play_loaded(Box::pin(episode), play_episode, text::link_not_opened(), cx);
}

/// Requests a song. `None` in the answer means that it doesn't exist.
pub fn song(id: SongId, cx: &App) -> Answer<Option<Arc<Song>>> {
    let songs = services(cx).ask(|it| it.songs(vec![id]));
    Box::pin(async move { Ok(songs.await?.into_iter().next().map(Arc::new)) })
}

/// Opens the link that the program was started with. Call once the main window
/// has its pages.
pub fn open_waiting(cx: &mut App) {
    if cx.has_global::<Waiting>() {
        let Waiting(link) = cx.remove_global();
        open(link, cx);
    }
}

/// `None` in the answer means that the item doesn't exist.
fn play_loaded<T: 'static>(
    item: Answer<Option<T>>,
    play: impl FnOnce(T, &mut App) + 'static,
    failure: &'static str,
    cx: &mut App,
) {
    cx.spawn(async move |cx| {
        let item = item.await;
        cx.update(|cx| match item {
            Ok(Some(item)) => play(item, cx),
            Ok(None) => toast(cx, Toast::new(text::no_such_song())),
            Err(error) => toast(cx, words::failed(failure, &error)),
        });
    })
    .detach();
}

/// Plays the song of a link now and then continues with the queue.
pub fn play(song: Arc<Song>, cx: &mut App) {
    let source = Source {
        origin: Origin::Other,
        name: text::link().into(),
        scene: Scene::Elsewhere,
    };
    play_from(&Pick::from(song), source, cx);
}

/// Like [`play`], for a song or a local file from anywhere.
pub fn play_from(pick: &Pick, source: Source, cx: &mut App) {
    if let Track::Song(_) = pick.track {
        let songs = services(cx).songs.clone();
        songs.update(cx, |songs, cx| songs.add([pick.song.clone()], cx));
    }
    let candidate = match pick.is_playable(cx) {
        // The service may not allow it, but there is a local file.
        true => Candidate {
            play: Some(Playability::Playable),
            ..pick.candidate()
        },
        false => pick.candidate(),
    };
    cut_in(candidate, source, cx);
}

fn play_episode(episode: Episode, cx: &mut App) {
    if !episodes::stops(&episode, cx) {
        let source = episodes::source(episode.podcast.id, &episode.podcast.title);
        cut_in(episodes::candidate(&episode, cx), source, cx);
    }
}

/// Plays a track now and then continues with the queue. Resumes it if it is the
/// current track.
pub fn cut_in(candidate: Candidate, source: Source, cx: &mut App) {
    let track = candidate.track;
    let playback = services(cx).playback.read(cx);
    if playback.track() == Some(track) {
        if playback.plays(track) == Some(false) {
            playback.toggle(cx);
        }
        return;
    }
    if let Err(why) = services(cx).engine.player().cut_in(candidate, source) {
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
    fn the_website_passes_items_on() {
        let passed = |json: &str| passed_on(&format!("orpheus://{}", STANDARD.encode(json)));
        let song = r#"{"type":"song","id":"2735561038","cmd":"play","channel":"webset"}"#;
        assert_eq!(passed(song), Some(Link::Song(SongId(2735561038))));
        let person = r#"{"type":"home","id":"7","cmd":"play"}"#;
        assert_eq!(passed(person), Some(Link::Page(Route::Person(UserId(7)))));
        let changed = format!("ORPHEUS://{}/", STANDARD.encode(song));
        assert_eq!(passed_on(&changed), passed(song));
        for other in [
            "{}",
            r#"{"type":"mv","id":"7"}"#,
            r#"{"type":"song","id":"x"}"#,
            "song",
        ] {
            assert_eq!(passed(other), None, "{other}");
        }
        assert_eq!(passed_on("orpheus://openSomething"), None);
        assert_eq!(passed_on("https://music.163.com/song?id=7"), None);
    }

    #[test]
    fn cards_lead_to_items_before_web_pages() {
        let target = |addresses: &[&str]| {
            let addresses: Vec<Arc<str>> = addresses.iter().map(|&it| it.into()).collect();
            Target::of(&addresses)
        };
        let to = |route| Some(Target::Item(Link::Page(route)));
        let album = to(Route::Album(AlbumId(7)));
        assert_eq!(target(&["orpheus://album/7"]), album);
        assert_eq!(target(&["Orpheus://album/7/?autoplay=1"]), album);
        assert_eq!(
            target(&["orpheus://djradio/7"]),
            to(Route::Podcast(PodcastId(7)))
        );
        assert_eq!(
            target(&["orpheus://program/7"]),
            to(Route::Episode(EpisodeId(7)))
        );
        assert_eq!(target(&["orpheus://user/7"]), to(Route::Person(UserId(7))));
        let song = Some(Target::Item(Link::Song(SongId(7))));
        assert_eq!(target(&["orpheus://song/7"]), song);

        let page = "https://example.com/album/7";
        let site = "https://music.163.com/#/album?id=7";
        assert_eq!(target(&[page, "orpheus://album/7"]), album);
        assert_eq!(target(&["orpheus://mv/7", page, site]), album);
        let web = Some(Target::Web(page.into()));
        assert_eq!(target(&["orpheus://mv/7", page]), web);
        for other in [
            "orpheus://nm/openurl",
            "javascript:alert(1)",
            "file:///C:/a.exe",
            "",
        ] {
            assert_eq!(target(&[other]), None, "{other}");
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
