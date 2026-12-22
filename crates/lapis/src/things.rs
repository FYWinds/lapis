//! What pages show by its picture: a playlist, a chart, an album, an artist, a
//! podcast. Wherever one is seen, it is opened, played and pinned the same way.

use std::sync::Arc;

use gpui::{App, AsyncApp};
use lapis_model::{
    AlbumId, ArtistId, Artwork, EpisodeOrder, Origin, PlayMode, Playability, PlaylistId,
    PlaylistKind, PlaylistSummary, PodcastId, Result, Scene, Song, SongId, Track, UserId,
};
use lapis_player::queue::{Candidate, Source};
use lapis_store::Pin;
use lapis_ui::{IconName, Menu, MenuItem, Toast, ToastTone, toast};

use crate::account::needs_account;
use crate::route::Route;
use crate::services::services;
use crate::song_actions::{self, copy_link};
use crate::{arrangement, dialogs, network, playback, words};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Playlist(PlaylistId),
    Chart(PlaylistId),
    Album(AlbumId),
    Artist(ArtistId),
    Podcast(PodcastId),
    Person(UserId),
    Daily,
}

/// One of them, and what it is called.
#[derive(Debug, Clone)]
pub struct Thing {
    pub kind: Kind,
    pub title: Arc<str>,
    pub artwork: Artwork,
}

/// Everything in one of them, to be played.
struct Contents {
    list: Vec<Candidate>,
    /// The songs among them that are known.
    songs: Vec<Song>,
    source: Source,
}

impl Kind {
    pub fn route(self) -> Route {
        match self {
            Self::Playlist(id) | Self::Chart(id) => Route::Playlist(id),
            Self::Album(id) => Route::Album(id),
            Self::Artist(id) => Route::Artist(id),
            Self::Podcast(id) => Route::Podcast(id),
            Self::Person(id) => Route::Person(id),
            Self::Daily => Route::Daily,
        }
    }

    pub fn origin(self) -> Origin {
        match self {
            Self::Playlist(id) | Self::Chart(id) => Origin::Playlist(id),
            Self::Album(id) => Origin::Album(id),
            Self::Artist(id) => Origin::Artist(id),
            Self::Podcast(id) => Origin::Podcast(id),
            Self::Daily => Origin::Daily,
            // Nobody is a list of songs.
            Self::Person(_) => Origin::Other,
        }
    }

    fn pin(self) -> Option<Pin> {
        Some(match self {
            Self::Playlist(id) => Pin::Playlist(id),
            Self::Chart(id) => Pin::Chart(id),
            Self::Album(id) => Pin::Album(id),
            Self::Artist(id) => Pin::Artist(id),
            Self::Podcast(id) => Pin::Podcast(id),
            Self::Daily => Pin::Daily,
            Self::Person(_) => return None,
        })
    }

    /// Its name and number in addresses on the web.
    fn address(self) -> Option<(&'static str, u64)> {
        Some(match self {
            Self::Playlist(id) | Self::Chart(id) => ("playlist", id.0),
            Self::Album(id) => ("album", id.0),
            Self::Artist(id) => ("artist", id.0),
            Self::Podcast(id) => ("djradio", id.0),
            Self::Person(id) => ("user/home", id.0),
            Self::Daily => return None,
        })
    }

    /// Whether what plays is from it, and `true` while that is not paused.
    pub fn playing(self, cx: &App) -> Option<bool> {
        let playback = services(cx).playback.read(cx);
        (self.origin() != Origin::Other && playback.is_from(self.origin()))
            .then(|| playback.is_playing())
    }
}

impl Thing {
    /// Where what is played from it comes from.
    pub fn source(&self) -> Source {
        Source {
            origin: self.kind.origin(),
            name: self.title.clone(),
            scene: Scene::Elsewhere,
        }
    }
}

/// Asks for everything that is in it.
async fn contents(thing: Thing, cx: &mut AsyncApp) -> Result<Contents> {
    let of_songs = |songs: Vec<Song>| Contents {
        list: songs.iter().map(Candidate::from).collect(),
        songs,
        source: thing.source(),
    };
    match thing.kind {
        Kind::Playlist(id) | Kind::Chart(id) => {
            let answer = cx.update(|cx| services(cx).backend().playlist(id));
            let playlist = answer.await?;
            let source = playback::source(&playlist.summary);
            let songs = cx.update(|cx| services(cx).songs.clone());
            let (list, known) = songs.update(cx, |songs, cx| {
                songs.add(playlist.songs.clone(), cx);
                let ids = playlist.entries.iter().map(|entry| entry.song);
                let list = ids.map(|id| songs.candidate(id)).collect();
                (list, playlist.songs)
            });
            Ok(Contents {
                list,
                songs: known,
                source,
            })
        }
        Kind::Album(id) => {
            let answer = cx.update(|cx| services(cx).backend().album(id));
            Ok(of_songs(answer.await?.songs))
        }
        Kind::Artist(id) => {
            let answer = cx.update(|cx| services(cx).backend().artist(id));
            Ok(of_songs(answer.await?.top_songs))
        }
        Kind::Daily => {
            let answer = cx.update(|cx| services(cx).backend().daily_songs());
            let songs = answer.await?.into_iter().map(|daily| daily.song);
            Ok(of_songs(songs.collect()))
        }
        Kind::Podcast(id) => {
            let order = EpisodeOrder::Latest;
            let answer = cx.update(|cx| services(cx).backend().podcast_episodes(id, order, None));
            let episodes = answer.await?.items;
            Ok(Contents {
                list: episodes
                    .iter()
                    .map(|episode| Candidate {
                        podcast: Some(id),
                        ..Candidate::from(Track::Episode(episode.id))
                    })
                    .collect(),
                songs: Vec::new(),
                source: thing.source(),
            })
        }
        Kind::Person(_) => Ok(of_songs(Vec::new())),
    }
}

/// Asks for what is in it and does something with that, or says that it could
/// not be had.
fn with_contents(
    thing: &Thing,
    failure: &'static str,
    then: impl FnOnce(Contents, &mut App) + 'static,
    cx: &mut App,
) {
    let thing = thing.clone();
    cx.spawn(async move |cx| {
        let contents = contents(thing, cx).await;
        cx.update(|cx| {
            network::heard(&contents, cx);
            match contents {
                Ok(contents) => then(contents, cx),
                Err(error) => {
                    let failed = Toast::new(failure).description(words::trouble(&error));
                    toast(cx, failed.tone(ToastTone::Error));
                }
            }
        });
    })
    .detach();
}

/// Plays it without opening it. What plays from it already is paused, or goes
/// on.
pub fn play(thing: &Thing, cx: &mut App) {
    if thing.kind.playing(cx).is_some() {
        services(cx).playback.read(cx).toggle(cx);
    } else {
        play_anew(thing, false, cx);
    }
}

/// Plays it from its beginning, or shuffled.
pub fn play_anew(thing: &Thing, shuffled: bool, cx: &mut App) {
    with_contents(
        thing,
        "没能播放",
        move |contents, cx| {
            let playback = services(cx).playback.clone();
            playback.update(cx, |playback, cx| {
                if shuffled {
                    playback.choose_mode(PlayMode::Shuffle, true, cx);
                }
                let songs = services(cx).songs.clone();
                songs.update(cx, |songs, cx| songs.add(contents.songs, cx));
                playback.play_list(contents.list, None, contents.source, cx);
            });
        },
        cx,
    );
}

/// Plays it from one of its songs on.
pub fn play_from(thing: &Thing, song: SongId, cx: &mut App) {
    with_contents(
        thing,
        "没能播放",
        move |contents, cx| {
            let track = Track::Song(song);
            let at = (contents.list.iter()).position(|candidate| candidate.track == track);
            let songs = services(cx).songs.clone();
            songs.update(cx, |songs, cx| songs.add(contents.songs, cx));
            let playback = services(cx).playback.clone();
            playback.update(cx, |playback, cx| {
                playback.play_list(contents.list, at, contents.source, cx);
            });
        },
        cx,
    );
}

fn play_next(thing: &Thing, cx: &mut App) {
    let title = thing.title.clone();
    with_contents(
        thing,
        "没能加进来",
        move |contents, cx| {
            let songs = services(cx).songs.clone();
            songs.update(cx, |songs, cx| songs.add(contents.songs, cx));
            song_actions::line_up(&title, contents.list, contents.source, cx);
        },
        cx,
    );
}

/// Has all of its songs downloaded, whichever of them were known before.
fn download(thing: &Thing, cx: &mut App) {
    let failure = "没能下载";
    with_contents(
        thing,
        failure,
        move |contents, cx| {
            let ids: Vec<_> = (contents.list.iter())
                .filter_map(|candidate| match candidate.track {
                    Track::Song(id) => Some(id),
                    Track::Episode(_) | Track::File(_) => None,
                })
                .collect();
            if contents.songs.len() == ids.len() {
                return download_songs(contents.songs, cx);
            }
            let answer = services(cx).backend().songs(ids);
            cx.spawn(async move |cx| {
                let songs = answer.await;
                cx.update(|cx| match songs {
                    Ok(songs) => download_songs(songs, cx),
                    Err(error) => {
                        let failed = Toast::new(failure).description(words::trouble(&error));
                        toast(cx, failed.tone(ToastTone::Error));
                    }
                });
            })
            .detach();
        },
        cx,
    );
}

fn download_songs(songs: Vec<Song>, cx: &mut App) {
    let songs = songs
        .into_iter()
        .filter(|song| song.access.play == Playability::Playable);
    song_actions::download(songs.map(Arc::new).collect(), cx);
}

/// How an account stands to a playlist, as far as is known.
fn kind_of(id: PlaylistId, cx: &App) -> PlaylistKind {
    let library = services(cx).library.read(cx);
    let playlists = library.playlists().value().map_or(&[][..], Vec::as_slice);
    (playlists.iter().find(|playlist| playlist.id == id))
        .map_or(PlaylistKind::Other, |playlist| playlist.kind)
}

fn keep(thing: &Thing, cx: &App) -> Option<MenuItem> {
    let (Kind::Playlist(id) | Kind::Chart(id)) = thing.kind else {
        return None;
    };
    let on = match kind_of(id, cx) {
        PlaylistKind::Own | PlaylistKind::Liked => return None,
        PlaylistKind::Subscribed => false,
        PlaylistKind::Other => true,
    };
    let (icon, label) = if on {
        (IconName::Star, "收藏")
    } else {
        (IconName::HeartOff, "取消收藏")
    };
    let item = needs_account(MenuItem::new(label).icon(icon), cx);
    // As much of it as a list of playlists shows.
    let playlist = PlaylistSummary {
        id,
        title: thing.title.clone(),
        artwork: thing.artwork.clone(),
        owner: None,
        kind: PlaylistKind::Other,
        private: false,
        song_count: None,
        songs_changed_at: None,
        play_count: 0,
    };
    Some(item.on_select(move |_, cx| {
        if on {
            dialogs::subscribe(playlist.clone(), true, cx);
        } else {
            dialogs::unsubscribe(id, cx);
        }
    }))
}

/// What can be done with it, the same wherever it is seen.
pub fn menu(thing: &Thing, cx: &App) -> Menu {
    let on = |label: &'static str, icon: IconName, act: fn(&Thing, &mut App)| {
        let thing = thing.clone();
        MenuItem::new(label)
            .icon(icon)
            .on_select(move |_, cx| act(&thing, cx))
    };
    let mut menu = Menu::new();
    let has_songs = !matches!(thing.kind, Kind::Person(_));
    if has_songs {
        let (icon, next) = song_actions::next_words(cx);
        menu = menu
            .item(on("播放", IconName::Play, |thing, cx| {
                play_anew(thing, false, cx);
            }))
            .item(on("随机播放", IconName::Shuffle, |thing, cx| {
                play_anew(thing, true, cx);
            }))
            .item(on(next, icon, play_next))
            .separator();
    }
    if let Some(keep) = keep(thing, cx) {
        menu = menu.item(keep);
    }
    if let Some(pin) = thing.kind.pin() {
        menu = menu.item(arrangement::pin_item(pin, thing.title.clone().into(), cx));
    }
    if let Some((kind, id)) = thing.kind.address() {
        let title = thing.title.clone();
        let link = MenuItem::new("复制链接").icon(IconName::Link);
        menu = menu.item(link.on_select(move |_, cx| copy_link(kind, id, &title, cx)));
    }
    if has_songs && !matches!(thing.kind, Kind::Podcast(_)) {
        menu = menu.item(on("下载全部", IconName::Download, download));
    }
    match thing.kind {
        Kind::Playlist(id) if kind_of(id, cx) == PlaylistKind::Own => {
            let title = thing.title.clone();
            menu.separator().item(
                MenuItem::new("删除歌单")
                    .icon(IconName::Trash)
                    .danger()
                    .on_select(move |_, cx| dialogs::delete_playlist(id, title.clone(), cx)),
            )
        }
        _ => menu,
    }
}
