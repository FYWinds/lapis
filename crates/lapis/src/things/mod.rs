//! What pages show by its picture: a playlist, a chart, an album, an artist, a
//! podcast. Wherever one is seen, it is opened, played and pinned the same way.

pub mod cards;
pub mod episodes;
pub mod people;
pub mod song_actions;
pub mod song_marks;
pub mod song_rows;
pub mod tag_picker;

use std::sync::Arc;
use std::time::Duration;

use gpui::{App, AsyncApp};
use lapis_model::{
    AlbumId, AlbumSummary, ArtistId, ArtistSummary, Artwork, EpisodeOrder, Origin, PlayMode,
    Playability, PlaylistId, PlaylistKind, PlaylistSummary, PodcastId, PodcastSummary, Result,
    Scene, Song, SongId, Track, UserId,
};
use lapis_player::queue::{Candidate, Source};
use lapis_store::{CacheKey, Cached, Pin, Reply};
use lapis_ui::{IconName, Menu, MenuItem, Wording, toast};

use crate::data::{arrangement, collection, scripts, stock::Item as _};
use crate::playing::playback;
use crate::services::services;
use crate::shell::account::{Act, needs_account};
use crate::shell::route::Route;
use crate::text::{common, things as text};
use crate::things::song_actions::copy_link;
use crate::{dialogs, words};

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
    pub summary: Summary,
}

/// What there is to know about it for taking it into the collection.
#[derive(Debug, Clone)]
pub enum Summary {
    /// Its number and name have to do.
    Unknown,
    Playlist(Arc<PlaylistSummary>),
    Album(Arc<AlbumSummary>),
    Artist(Arc<ArtistSummary>),
    Podcast(Arc<PodcastSummary>),
}

/// Everything in one of them, to be played.
struct Contents {
    list: Vec<Candidate>,
    /// The songs among them that are known.
    songs: Vec<Arc<Song>>,
    source: Source,
}

impl Kind {
    pub fn route(self) -> Route {
        match self {
            Self::Playlist(id) => Route::Playlist(id),
            Self::Chart(id) => Route::Chart(id),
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
        let origin = Some(self.origin()).filter(|origin| *origin != Origin::Other)?;
        services(cx).playback.read(cx).plays_from(origin)
    }
}

impl Thing {
    /// What it is called, for showing it.
    pub fn name(&self, cx: &App) -> Wording {
        let script = match (&self.summary, self.kind) {
            (Summary::Album(album), _) => scripts::album(album, cx).title,
            (_, Kind::Album(_)) => scripts::titled(&self.title, &[], cx).title,
            (_, Kind::Artist(_)) => scripts::name(&self.title, cx),
            _ => scripts::sentence(&self.title, cx),
        };
        Wording::new(self.title.clone(), script)
    }

    /// Where what is played from it comes from.
    pub fn source(&self) -> Source {
        Source {
            origin: self.kind.origin(),
            name: self.title.clone(),
            scene: Scene::Elsewhere,
        }
    }
}

/// What was kept will do when nothing better can be had.
async fn or_kept<T>(answer: Result<T>, kept: Reply<Option<Cached<T>>>) -> Result<T> {
    match answer {
        Err(error) if !error.is_gone() => match kept.await {
            Ok(Some(kept)) => Ok(kept.value),
            _ => Err(error),
        },
        answer => answer,
    }
}

/// Asks for everything that is in it.
async fn contents(thing: Thing, cx: &mut AsyncApp) -> Result<Contents> {
    let of_songs = |songs: Vec<Song>| Contents {
        list: songs.iter().map(Candidate::from).collect(),
        songs: songs.into_iter().map(Arc::new).collect(),
        source: thing.source(),
    };
    match thing.kind {
        Kind::Playlist(id) | Kind::Chart(id) => {
            let answer = cx.update(|cx| services(cx).ask(|it| it.playlist(id)));
            let answer = answer.await;
            let profile = cx.update(|cx| services(cx).engine.profile());
            if let Ok(playlist) = &answer {
                // What it is called is known later, too, when one goes on with it.
                drop(profile.cache_playlist(playlist.clone()));
            }
            let playlist = or_kept(answer, profile.cached_playlist(id)).await?;
            let source = playback::source(&playlist.summary);
            let known = playlist.entries.iter().map(|entry| entry.song).collect();
            let known = profile.cached_songs(known).await.unwrap_or_default();
            // Whether an old one that is grey plays by now, the player finds out.
            let known = known
                .into_iter()
                .filter(|song| song.is_within(song.value.lasts()));
            let known: Vec<_> = known.map(|song| Arc::new(song.value)).collect();
            let songs = cx.update(|cx| services(cx).songs.clone());
            let list = songs.update(cx, |songs, cx| {
                songs.add(known.iter().cloned(), cx);
                let ids = playlist.entries.iter().map(|entry| entry.song);
                ids.map(|id| songs.candidate(id)).collect()
            });
            Ok(Contents {
                list,
                songs: known,
                source,
            })
        }
        Kind::Album(id) => {
            let answer = cx.update(|cx| services(cx).ask(|it| it.album(id)));
            let answer = answer.await;
            let profile = cx.update(|cx| services(cx).engine.profile());
            if let Ok(album) = &answer {
                drop(profile.cache(CacheKey::album(id), album.clone()));
            }
            let album = or_kept(answer, profile.cached(CacheKey::album(id))).await?;
            Ok(of_songs(album.songs))
        }
        Kind::Artist(id) => {
            let answer = cx.update(|cx| services(cx).ask(|it| it.artist(id)));
            Ok(of_songs(answer.await?.top_songs))
        }
        Kind::Daily => {
            let answer = cx.update(|cx| services(cx).ask(|it| it.daily_songs()));
            let songs = answer.await?.into_iter().map(|daily| daily.song);
            Ok(of_songs(songs.collect()))
        }
        Kind::Podcast(id) => {
            let order = EpisodeOrder::Latest;
            let answer =
                cx.update(|cx| services(cx).ask(|it| it.podcast_episodes(id, order, None)));
            let all = answer.await?.items;
            let list = cx.update(|cx| {
                let candidate = |episode| episodes::candidate(episode, cx);
                all.iter().map(candidate).collect()
            });
            Ok(Contents {
                list,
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
        cx.update(|cx| match contents {
            Ok(contents) => {
                let songs = services(cx).songs.clone();
                songs.update(cx, |songs, cx| {
                    songs.add(contents.songs.iter().cloned(), cx)
                });
                then(contents, cx);
            }
            Err(error) => {
                toast(cx, words::failed(failure, &error));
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
        text::play_failed(),
        move |contents, cx| {
            let playback = services(cx).playback.clone();
            playback.update(cx, |playback, cx| {
                if shuffled {
                    playback.choose_mode(PlayMode::Shuffle, cx);
                }
                playback.play_list(contents.list, None, contents.source, cx);
            });
        },
        cx,
    );
}

/// What a press on a song in it does: that one plays, or is paused.
pub fn press(thing: &Thing, song: SongId, cx: &mut App) {
    let playback = services(cx).playback.read(cx);
    if playback.track() == Some(Track::Song(song)) {
        playback.toggle(cx);
    } else {
        play_from(thing, song, cx);
    }
}

/// Plays it from one of its songs on.
pub fn play_from(thing: &Thing, song: SongId, cx: &mut App) {
    play_at(thing, Track::Song(song), None, cx);
}

/// Goes on with it where it was left: at a moment of one of its tracks.
pub fn go_on(thing: &Thing, track: Track, moment: Duration, cx: &mut App) {
    play_at(thing, track, Some(moment), cx);
}

fn play_at(thing: &Thing, track: Track, moment: Option<Duration>, cx: &mut App) {
    with_contents(
        thing,
        text::play_failed(),
        move |contents, cx| {
            let at = (contents.list.iter()).position(|candidate| candidate.track == track);
            // It may have been taken out meanwhile.
            if let Some(moment) = moment.filter(|_| at.is_some()) {
                services(cx).engine.player().set_start(track, Some(moment));
            }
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
        text::queue_failed(),
        move |contents, cx| {
            song_actions::line_up(&title, contents.list, contents.source, cx);
        },
        cx,
    );
}

/// Has all of its songs downloaded, whichever of them were known before.
pub fn download(thing: &Thing, cx: &mut App) {
    let failure = crate::text::song_actions::download_failed();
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
            let answer = services(cx).ask(|it| it.songs(ids));
            cx.spawn(async move |cx| {
                let songs = answer.await;
                cx.update(|cx| match songs {
                    Ok(songs) => download_songs(songs.into_iter().map(Arc::new), cx),
                    Err(error) => {
                        toast(cx, words::failed(failure, &error));
                    }
                });
            })
            .detach();
        },
        cx,
    );
}

fn download_songs(songs: impl IntoIterator<Item = Arc<Song>>, cx: &mut App) {
    let songs = songs.into_iter();
    let songs = songs.filter(|song| song.access.play == Playability::Playable);
    song_actions::download(songs.collect(), cx);
}

/// How an account stands to a playlist, as far as is known.
fn kind_of(id: PlaylistId, cx: &App) -> PlaylistKind {
    let library = services(cx).library.read(cx);
    let playlists = library.playlists().value().map_or(&[][..], Vec::as_slice);
    (playlists.iter().find(|playlist| playlist.id == id))
        .map_or(PlaylistKind::Other, |playlist| playlist.kind)
}

/// Whether the account has it in its collection. `None` for what cannot be
/// there, or is the account's own.
pub fn is_kept(thing: &Thing, cx: &App) -> Option<bool> {
    let collection = services(cx).collection.read(cx);
    Some(match (&thing.summary, thing.kind) {
        (Summary::Album(it), _) => collection
            .shelf::<AlbumSummary>()
            .has(it.id.0)
            .unwrap_or(false),
        (Summary::Artist(it), _) => collection
            .shelf::<ArtistSummary>()
            .has(it.id.0)
            .unwrap_or(false),
        (Summary::Podcast(it), _) => collection
            .shelf::<PodcastSummary>()
            .has(it.id.0)
            .unwrap_or(false),
        (_, Kind::Playlist(id) | Kind::Chart(id)) => match kind_of(id, cx) {
            PlaylistKind::Own | PlaylistKind::Liked => return None,
            PlaylistKind::Subscribed => true,
            PlaylistKind::Other => false,
        },
        _ => return None,
    })
}

/// Takes it into the collection of the account or out of it, and says so.
pub fn keep(thing: &Thing, on: bool, cx: &mut App) {
    match (&thing.summary, thing.kind) {
        (Summary::Album(it), _) => collection::keep((**it).clone(), on, cx),
        (Summary::Artist(it), _) => collection::keep((**it).clone(), on, cx),
        (Summary::Podcast(it), _) => collection::keep((**it).clone(), on, cx),
        (_, Kind::Playlist(id) | Kind::Chart(id)) if !on => dialogs::unsubscribe(id, cx),
        (Summary::Playlist(it), _) => dialogs::subscribe((**it).clone(), true, cx),
        (Summary::Unknown, Kind::Playlist(id) | Kind::Chart(id)) => {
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
            dialogs::subscribe(playlist, true, cx);
        }
        _ => {}
    }
}

/// What taking it into the collection is called, and the reason why that
/// cannot be done now.
pub fn keep_words(thing: &Thing, kept: bool) -> (Act, &'static str) {
    match (thing.kind, kept) {
        (Kind::Artist(_), false) => (Act::Follow, common::follow()),
        (Kind::Artist(_), true) => (Act::Follow, text::unfollow()),
        (Kind::Podcast(_), false) => (Act::Subscribe, text::subscribe()),
        (Kind::Podcast(_), true) => (Act::Subscribe, text::unsubscribe()),
        (_, false) => (Act::Keep, common::save()),
        (_, true) => (Act::Keep, text::unsave()),
    }
}

fn keep_item(thing: &Thing, cx: &App) -> Option<MenuItem> {
    let kept = is_kept(thing, cx)?;
    let icon = if kept {
        IconName::HeartOff
    } else {
        IconName::Star
    };
    let label = keep_words(thing, kept).1;
    let item = needs_account(MenuItem::new(label).icon(icon), cx);
    let thing = thing.clone();
    Some(item.on_select(move |_, cx| keep(&thing, !kept, cx)))
}

/// The menu of a song in it.
pub fn song_menu(thing: &Thing, song: SongId, cx: &App) -> Menu {
    let known = services(cx).songs.read(cx).song(song).cloned();
    let pick = known.map(|known| song_actions::Pick {
        track: Track::Song(song),
        song: known,
        podcast: None,
    });
    let of = thing.clone();
    let play = move |cx: &mut App| play_from(&of, song, cx);
    song_actions::menu(pick.into_iter().collect(), thing.source(), play, cx)
}

/// What can be done with it, the same wherever it is seen.
pub fn menu(thing: &Thing, cx: &App) -> Menu {
    menu_of(thing, false, cx)
}

/// The same among what the account collected, where one comes to clear up:
/// giving it up stands by itself.
pub fn menu_on_shelf(thing: &Thing, cx: &App) -> Menu {
    menu_of(thing, true, cx)
}

fn menu_of(thing: &Thing, is_on_shelf: bool, cx: &App) -> Menu {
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
            .item(on(common::play(), IconName::Play, |thing, cx| {
                play_anew(thing, false, cx);
            }))
            .item(on(common::shuffle(), IconName::Shuffle, |thing, cx| {
                play_anew(thing, true, cx);
            }))
            .item(on(next, icon, play_next))
            .separator();
    }
    let mut keep = keep_item(thing, cx);
    if !is_on_shelf && let Some(keep) = keep.take() {
        menu = menu.item(keep);
    }
    if let Some(pin) = thing.kind.pin() {
        menu = menu.item(arrangement::pin_item(pin, thing.title.clone().into(), cx));
    }
    if let Some((kind, id)) = thing.kind.address() {
        let title = thing.title.clone();
        let link = MenuItem::new(common::copy_link()).icon(IconName::Link);
        menu = menu.item(link.on_select(move |_, cx| copy_link(kind, id, &title, cx)));
    }
    if has_songs && !matches!(thing.kind, Kind::Podcast(_)) {
        menu = menu.item(on(text::download_all(), IconName::Download, download));
    }
    if let Some(keep) = keep {
        menu = menu.separator().item(keep.danger());
    }
    match thing.kind {
        Kind::Playlist(id) if kind_of(id, cx) == PlaylistKind::Own => {
            let title = thing.title.clone();
            menu.separator().item(
                MenuItem::new(text::delete_playlist())
                    .icon(IconName::Trash)
                    .danger()
                    .on_select(move |_, cx| dialogs::delete_playlist(id, title.clone(), cx)),
            )
        }
        _ => menu,
    }
}
