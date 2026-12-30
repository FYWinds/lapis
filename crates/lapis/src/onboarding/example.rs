//! A small, fixed set of made-up music. The preview pages show it on the first
//! start, when the user has no content of their own yet.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use gpui::{App, AppContext as _, Entity};
use lapis_model::{
    Access, Account, Album, AlbumId, AlbumKind, AlbumRef, AlbumSummary, ArtistId, ArtistRef,
    Artwork, Chart, ChartGroup, DailySong, Episode, EpisodeId, Feature, FeatureTarget, HomeContent,
    HomeKind, HomeSection, LastRank, LyricLine, LyricSheet, LyricWord, Lyrics, Membership, Origin,
    Pick, Playability, Playlist, PlaylistCard, PlaylistId, PlaylistKind, PlaylistSummary,
    PodcastId, PodcastRef, Quality, Song, SongId, Track, TrackEntry, UserId, UserRef,
};
use lapis_player::queue::{Candidate, Queue};
use lapis_store::{
    EpisodeProgress, HomeShelf, Layout, ListFace, ListProgress, ListSpot, Settings, ShelfPlace,
    SongPlays, UnfinishedEpisode,
};

use crate::data::arrangement::Arrangement;
use crate::data::artwork::ArtworkCache;
use crate::data::charts::Charts;
use crate::data::days;
use crate::data::library::Library;
use crate::data::songs::Songs;
use crate::lyrics::CurrentLyrics;
use crate::pages::{HomeData, HomeGiven, HomePast};
use crate::playing::playback::{self, Playback};
use crate::services::Example;
use crate::text::onboarding_preview as text;

/// Number of sample pictures. The song covers come first.
pub const PICTURES: usize = 31;
/// Index of the user's avatar, and of the first playlist and podcast pictures.
const USER: usize = 27;
const LISTS: usize = 12;
const TALKS: usize = 28;

/// Sample IDs start here, beyond any ID the service uses.
const FIRST: u64 = 1 << 60;

const HOUR: i64 = 60 * 60 * 1000;
const DAY: i64 = 24 * HOUR;

/// Initial playback position, in the middle of the lyrics.
const BEGIN: Duration = Duration::from_secs(47);
/// When the first line starts, the interval between lines, and the fraction of
/// that interval that is sung.
const SUNG_FROM: Duration = Duration::from_secs(8);
const LINE: Duration = Duration::from_secs(9);
const SINGS: f32 = 0.7;

fn number(at: usize) -> u64 {
    FIRST + at as u64
}

/// Splits each line into its parts, which are separated by ` / `.
pub fn list<const N: usize>(lines: &'static str) -> impl Iterator<Item = [&'static str; N]> {
    lines.lines().map(|line| {
        let mut parts = line.split(" / ");
        std::array::from_fn(|_| parts.next().unwrap_or_default())
    })
}

fn picture(at: usize) -> Artwork {
    Artwork::Remote(address(at))
}

fn address(at: usize) -> Arc<str> {
    format!("example:{at}").into()
}

fn songs() -> Vec<Song> {
    let songs = list(text::songs()).enumerate();
    let songs = songs.map(|(at, [title, artist, album])| Song {
        id: SongId(number(at)),
        title: title.into(),
        subtitle: None,
        artists: [ArtistRef {
            id: Some(ArtistId(number(at))),
            name: artist.into(),
        }]
        .into(),
        album: AlbumRef {
            id: Some(AlbumId(number(at))),
            name: album.into(),
            artwork: picture(at),
        },
        duration: Duration::from_secs(156 + (at as u64 * 37) % 120),
        disc: 1,
        number: 1,
        released_at: None,
        in_cloud: false,
        loudness: None,
        access: Access {
            best: Some(match at % 3 {
                0 => Quality::HiRes,
                _ => Quality::Lossless,
            }),
            ..Access::FREE
        },
    });
    songs.collect()
}

fn lyrics() -> Lyrics {
    let lines = (0_u32..).zip(text::lyrics().lines()).map(|(at, line)| {
        let start = SUNG_FROM + LINE * at;
        let each = LINE.mul_f32(SINGS) / line.chars().count().max(1) as u32;
        let words = (0_u32..).zip(line.chars()).map(|(at, letter)| LyricWord {
            start: start + each * at,
            end: start + each * (at + 1),
            text: letter.to_string().into(),
        });
        LyricLine {
            start,
            end: Some(start + LINE.mul_f32(SINGS)),
            text: line.into(),
            words: words.collect(),
            translation: None,
            romanization: None,
        }
    });
    Lyrics::Written(LyricSheet {
        credits: Arc::default(),
        timed: true,
        lines: lines.collect(),
    })
}

fn user() -> UserRef {
    UserRef {
        id: UserId(FIRST),
        name: text::user().into(),
        avatar: picture(USER),
    }
}

/// The user's playlists. The first one is the liked songs.
fn playlists() -> Vec<PlaylistSummary> {
    let of = |kind, lines: &'static str| lines.lines().map(move |title| (kind, title));
    let all = of(PlaylistKind::Liked, text::liked())
        .chain(of(PlaylistKind::Own, text::own()))
        .chain(of(PlaylistKind::Subscribed, text::saved()));
    let all = all.enumerate().map(|(at, (kind, title))| PlaylistSummary {
        id: PlaylistId(number(at)),
        title: title.into(),
        artwork: picture(LISTS + at),
        owner: Some(user()),
        kind,
        private: false,
        song_count: Some(24 + 17 * at as u32),
        songs_changed_at: None,
        play_count: 0,
    });
    all.collect()
}

/// Recommended playlists.
fn suggestions() -> Vec<PlaylistCard> {
    let cards = text::playlists().lines().enumerate();
    let cards = cards.map(|(at, title)| PlaylistCard {
        id: PlaylistId(number(100 + at)),
        title: title.into(),
        artwork: picture(LISTS + 7 + at),
        play_count: 186_000 + 97_300 * at as u64,
    });
    cards.collect()
}

/// A playlist with ten of the songs, starting with the one at index `turn`.
fn with_songs(
    id: PlaylistId,
    title: Arc<str>,
    artwork: Option<Artwork>,
    turn: usize,
    songs: &[Song],
) -> Playlist {
    let mut songs = songs.to_vec();
    songs.rotate_left(turn);
    songs.truncate(10);
    let last = [LastRank::At(3), LastRank::At(1), LastRank::New];
    let entries = songs.iter().zip(last.into_iter().cycle());
    let entries = entries.map(|(song, last_rank)| TrackEntry {
        song: song.id,
        added_at: None,
        last_rank,
    });
    Playlist {
        summary: PlaylistSummary {
            id,
            title,
            artwork: artwork.unwrap_or_else(|| songs[0].album.artwork.clone()),
            owner: None,
            kind: PlaylistKind::Other,
            private: false,
            song_count: Some(songs.len() as u32),
            songs_changed_at: None,
            play_count: 0,
        },
        description: None,
        tags: Arc::default(),
        created_at: 0,
        updated_at: days::stamp(),
        subscriber_count: 0,
        share_count: 0,
        comment_count: 0,
        entries: entries.collect(),
        songs,
    }
}

fn charts(songs: &[Song]) -> Vec<Playlist> {
    let charts = list(text::charts()).enumerate().map(|(at, [title, _])| {
        let id = PlaylistId(number(200 + at));
        with_songs(id, title.into(), None, 6 + 5 * at, songs)
    });
    charts.collect()
}

fn albums(songs: &[Song]) -> Vec<Album> {
    let new = songs.iter().rev().take(4).enumerate();
    let albums = new.map(|(at, song)| {
        let id = song.album.id.expect("every sample song has an album ID");
        let others = songs.iter().skip(8 * at % 16).take(5 + at);
        Album {
            summary: AlbumSummary {
                id,
                title: song.album.name.clone(),
                artwork: song.album.artwork.clone(),
                artists: song.artists.clone(),
                kind: Some(AlbumKind::Album),
                released_at: Some(days::stamp() - (at as i64 + 1) * DAY),
            },
            description: None,
            company: None,
            songs: std::iter::once(song).chain(others).cloned().collect(),
            unreleased: 0,
            bought: None,
            stats: None,
        }
    });
    albums.collect()
}

fn episodes() -> Vec<Episode> {
    let episodes = list(text::episodes()).enumerate();
    let episodes = episodes.map(|(at, [title, podcast])| Episode {
        id: EpisodeId(number(at)),
        title: title.into(),
        artwork: picture(TALKS + at),
        podcast: PodcastRef {
            id: PodcastId(number(at)),
            title: podcast.into(),
            artwork: picture(TALKS + at),
        },
        host: None,
        play_count: 0,
        mark: None,
        number: None,
        published_at: Some(days::stamp() - (at as i64 + 1) * DAY),
        duration: Duration::from_secs(60 * (38 + 13 * at as u64)),
        description: None,
        songs: Vec::new(),
    });
    episodes.collect()
}

fn past(songs: &[Song], playlists: &[PlaylistSummary]) -> HomePast {
    let now = days::stamp();
    let lists = playlists.iter().skip(2).zip([9, 3]).enumerate();
    let lists = lists.map(|(at, (playlist, index))| ListProgress {
        origin: Origin::Playlist(playlist.id),
        face: Some(ListFace {
            title: playlist.title.clone(),
            artwork: playlist.artwork.clone(),
        }),
        spot: ListSpot {
            track: Track::Song(songs[index].id),
            index: index as u32,
            count: 24,
            shuffled: false,
            position: Duration::from_secs(80),
        },
        at: now - (2 * at as i64 + 1) * 3 * HOUR,
    });
    let minutes = [30, 45, 20, 62, 38, 70, 25, 52, 34, 76, 48, 61, 95, 40];
    let top = songs.iter().skip(3).take(6).zip((4..10).rev());
    HomePast {
        lists: lists.collect(),
        days: minutes.map(|minutes| Duration::from_secs(60 * minutes)),
        top: top
            .map(|(song, times)| SongPlays {
                song: song.id,
                times,
                listened: song.duration * times,
            })
            .collect(),
    }
}

fn unfinished(episode: Episode) -> UnfinishedEpisode {
    UnfinishedEpisode {
        progress: EpisodeProgress {
            episode: episode.id,
            podcast: episode.podcast.id,
            position: episode.duration.mul_f32(0.4),
            duration: episode.duration,
            finished: false,
            at: days::stamp() - 5 * HOUR,
        },
        episode: Some(episode),
    }
}

/// Data for the home pages. The example's services must be active.
pub fn home(cx: &mut App) -> Entity<HomeData> {
    let songs = songs();
    let albums = albums(&songs);
    let lists = charts(&songs);
    let schedules = list(text::charts()).map(|[_, schedule]| schedule);
    let charts = lists.iter().zip(schedules).map(|(chart, schedule)| Chart {
        id: chart.summary.id,
        title: chart.summary.title.clone(),
        artwork: chart.summary.artwork.clone(),
        schedule: schedule.into(),
        top: HomeData::places(chart),
    });
    let group = ChartGroup {
        name: text::chart_group().into(),
        charts: charts.collect(),
    };
    let section = |content| HomeSection {
        title: "".into(),
        content,
    };
    let releases = HomeContent::Releases {
        songs: Vec::new(),
        albums: albums.iter().map(|album| album.summary.clone()).collect(),
    };
    let reasons = text::reasons().lines().map(|it| Some(it.into()));
    // The current song was played from a playlist, so it isn't a daily song.
    let daily = songs.iter().skip(1);
    let daily = daily.zip(reasons.chain(std::iter::repeat(None)));
    let daily = daily.map(|(song, reason)| DailySong {
        song: song.clone(),
        reason,
        alg: None,
    });
    let suggestions = suggestions();
    let features = suggestions.iter().zip(list(text::features()));
    let features = features.map(|(card, [title, reason])| Feature {
        target: FeatureTarget::Playlist(card.id),
        title: title.into(),
        subtitle: Some(card.title.clone()),
        reason: Some(reason.into()),
        artwork: card.artwork.clone(),
        songs: Vec::new(),
    });
    let suggested = suggestions.iter().enumerate().map(|(at, card)| {
        let artwork = Some(card.artwork.clone());
        with_songs(card.id, card.title.clone(), artwork, 2 + 3 * at, &songs)
    });
    let episodes = episodes();
    let given = HomeGiven {
        sections: vec![
            (
                HomeKind::Today,
                Some(section(HomeContent::Features(features.collect()))),
            ),
            (
                HomeKind::Playlists,
                Some(section(HomeContent::Playlists(suggestions.clone()))),
            ),
            (HomeKind::SimilarSongs, None),
            (HomeKind::StyleSongs, None),
            (HomeKind::MemberSongs, None),
            (HomeKind::NewReleases, Some(section(releases))),
            (HomeKind::MusicEpisodes, None),
            (HomeKind::EpisodePicks, None),
        ],
        charts: vec![group],
        daily: daily.collect(),
        past: past(&songs, &playlists()),
        unfinished: vec![unfinished(episodes[1].clone())],
        updates: episodes,
        albums,
        playlists: suggested.chain(lists).collect(),
    };
    cx.new(|cx| HomeData::given(given, cx))
}

/// Everything else in the example. `pictures` are its image files, by index.
pub fn content(settings: Arc<Settings>, pictures: Vec<Bytes>) -> Example {
    let songs = songs();
    let playlists = playlists();
    let mut queue = Queue::new(0);
    // Roaming would begin with this song, but hasn't been started.
    queue.prepare_roam(Vec::new());
    let _ = queue.restock(
        Some(vec![Pick {
            song: songs[6].id,
            play: Some(Playability::Playable),
            recommended: false,
            alg: None,
        }]),
        days::stamp(),
    );
    let list = songs
        .iter()
        .map(|song| Candidate::from(Track::Song(song.id)));
    let begun = queue.play(list, Some(0), playback::source(&playlists[1]));
    debug_assert!(begun.is_ok(), "every sample song is playable");
    let mut known = Charts::default();
    for chart in charts(&songs) {
        known.note(chart.summary.id);
    }
    // Shelves further down are never visible in the preview.
    let seen = [HomeShelf::Resume, HomeShelf::Playlists, HomeShelf::Charts];
    let layout = Layout {
        shelves: HomeShelf::ALL
            .map(|shelf| ShelfPlace {
                shelf,
                shown: seen.contains(&shelf),
            })
            .into(),
        ..Layout::default()
    };
    let account = Account {
        user: user(),
        membership: Membership::Vip,
        music_package: false,
    };
    let liked: Vec<SongId> = songs.iter().step_by(3).map(|song| song.id).collect();
    let files = pictures.into_iter().enumerate();
    let files: HashMap<Arc<str>, Bytes> = files.map(|(at, file)| (address(at), file)).collect();
    Example {
        settings,
        library: Library::given(account, playlists, liked),
        charts: known,
        artwork: ArtworkCache::given(files),
        lyrics: CurrentLyrics::given(songs[0].id, lyrics()),
        playback: Playback::pretend(queue, Arc::new(songs[0].clone()), BEGIN),
        songs: Songs::given(songs.into_iter().map(Arc::new)),
        arrangement: Arrangement::given(layout),
    }
}
