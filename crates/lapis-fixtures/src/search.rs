//! Search results. Some queries show special cases:
//!
//! - `北到电台` is corrected to `北岛电台`;
//! - `旧城合唱团` finds only songs and an album;
//! - `没有这回事` finds nothing;
//! - `断线` finds many results, but loading each further page fails once;
//! - `不数数` does not return the number of results.
//!
//! The kind of the best match depends on these words in the query: `专辑`,
//! `歌单`, `播客`.

use std::ops::Range;
use std::sync::Arc;

use lapis_model::{
    AlbumId, AlbumSummary, ArtistId, ArtistSummary, Artwork, BestMatch, Correction, Cursor,
    Episode, Exact, Excerpt, HotMark, HotSearch, LyricMatch, Page, Person, PlaylistKind,
    PlaylistSummary, PodcastSummary, SearchKind, SearchOverview, SearchQuery, Song, Suggestion,
    Suggestions, UserId, UserRef,
};

use super::albums::{self, Kept};
use super::backend::now;
use super::catalogue::{self, mix, picture};
use super::podcasts::{some_episode, some_podcast};
use super::{home, people};

const WRONG: &str = "北到电台";
const RIGHT: &str = "北岛电台";

pub fn hot() -> Vec<HotSearch> {
    let hot = |words: &str, mark| HotSearch {
        words: words.into(),
        mark,
    };
    vec![
        hot("北岛电台", Some(HotMark::Blazing)),
        hot("午夜来信", Some(HotMark::Hot)),
        hot("雾港乐队", Some(HotMark::New)),
        hot("适合下雨天听的歌单", None),
        hot("Mono Harbor", Some(HotMark::Rising)),
        hot("旧城合唱团", None),
        hot("第七号仓库 专辑", Some(HotMark::Recommended)),
        hot("晚安电波 播客", None),
        hot(
            "一个长到一行放不下所以要在末尾截断的热门搜索词",
            Some(HotMark::Hot),
        ),
        hot("长夏", None),
        hot("耳机新品", Some(HotMark::Advert)),
        hot("凌晨三点的灯塔", None),
        hot("不会出现在前十二个里的词", None),
    ]
}

fn hits(text: &str, typed: &str) -> Vec<Range<usize>> {
    text.match_indices(typed)
        .map(|(at, hit)| at..at + hit.len())
        .collect()
}

pub fn suggestions(typed: &str) -> Suggestions {
    let typed = typed.trim();
    if typed.is_empty() || typed.contains("没有") {
        return Suggestions::default();
    }
    let word = |text: String| Suggestion {
        hits: hits(&text, typed),
        words: text.into(),
    };
    let words = vec![
        word(format!("{typed}电台")),
        word(format!("{typed} 现场")),
        word(format!(
            "在深夜的末班车上反复播放直到终点站才停下来的那首{typed}"
        )),
        word(format!("第一次听{typed}")),
        word(format!("{typed} 纯音乐 循环")),
        word("和输入的字没有关系的联想".to_owned()),
        word(format!("{typed}七号词，不该出现")),
    ];
    let seed = seed(typed);
    let mut artist = artist(typed, 0);
    artist.subtitle = Some("别名在括号里".into());
    Suggestions {
        words,
        direct: vec![
            BestMatch::Artist(artist),
            BestMatch::Album(album(seed)),
            BestMatch::Playlist(playlist(typed, 0)),
            BestMatch::Podcast(podcast(0)),
        ],
    }
}

fn seed(words: &str) -> u64 {
    words
        .bytes()
        .fold(7, |seed, byte| mix(seed ^ u64::from(byte)))
}

/// The words that are searched for, after correction.
fn meant(query: &SearchQuery) -> Arc<str> {
    if &*query.words == WRONG && query.exact.is_none() {
        return RIGHT.into();
    }
    query.words.clone()
}

/// The number of results of a kind. `None` stands for lyrics.
fn count(words: &str, kind: Option<SearchKind>) -> u64 {
    if words.contains("没有这回事") || words == WRONG {
        return 0;
    }
    let only_songs = words.contains("旧城合唱团");
    match kind {
        Some(SearchKind::Songs) if only_songs => 3,
        Some(SearchKind::Albums) if only_songs => 1,
        _ if only_songs => 0,
        Some(SearchKind::Songs) => 213,
        Some(SearchKind::Playlists) => 62,
        Some(SearchKind::Albums) => 42,
        Some(SearchKind::Artists) => 9,
        Some(SearchKind::Podcasts) => 12,
        Some(SearchKind::Episodes) => 34,
        Some(SearchKind::Users) => 48,
        None => 24,
    }
}

fn song(seed: u64, place: u64) -> Song {
    (0..)
        .find_map(|step| catalogue::some_song(mix(seed + place * 97 + step * 7)))
        .expect("most numbers have a song")
}

fn artist(words: &str, place: u64) -> ArtistSummary {
    let named = (1..=18).find(|&artist| catalogue::artist_name(artist).contains(words));
    let first = named.unwrap_or(1 + seed(words) % 18);
    albums::artist_summary(ArtistId(1 + (first - 1 + place) % 18))
}

fn album(dice: u64) -> AlbumSummary {
    albums::summary(AlbumId(1 + dice % catalogue::ALBUMS))
}

fn playlist(words: &str, place: u64) -> PlaylistSummary {
    let dice = mix(seed(words) + place);
    PlaylistSummary {
        id: home::some_playlist(seed(words) % 400 + place),
        title: match place % 3 {
            0 => format!("{words}，写作业的时候"),
            1 => format!("听{words}的那个夏天，和后来没有再见过的人，一共几十首慢慢听"),
            _ => format!("{words}全集"),
        }
        .into(),
        artwork: picture(dice % 70),
        owner: Some(UserRef {
            id: UserId(600 + place),
            name: "旧物商店".into(),
            avatar: Artwork::None,
        }),
        kind: PlaylistKind::Other,
        private: false,
        song_count: Some(8 + (dice >> 9) as u32 % 200),
        songs_changed_at: None,
        play_count: (dice >> 20) % 900_000,
    }
}

fn podcast(place: u64) -> PodcastSummary {
    some_podcast(place, now())
}

fn episode(seed: u64, place: u64) -> Episode {
    some_episode(seed % 300 + place * 7, now())
}

fn lyric(words: &str, seed: u64, place: u64) -> LyricMatch {
    let line = match place % 6 {
        0 => format!("我们说好在{words}见，谁都没有先到"),
        1 => format!("你还记不记得{words}，那晚的风很轻"),
        2 => format!("把{words}写进一封没有寄的信"),
        3 => format!("后来每次听到{words}我都会停一下"),
        4 => format!("{words}啊，慢一点再亮"),
        _ => "这一句里没有要找的字".to_owned(),
    };
    LyricMatch {
        song: song(seed + 3, place),
        line: line.into(),
    }
}

pub fn overview(query: &SearchQuery, people: &Kept<UserId>) -> SearchOverview {
    let words = meant(query);
    let seed = seed(&words);
    let corrected = (words != query.words).then(|| Correction {
        words: words.clone(),
        original: SearchQuery {
            words: query.words.clone(),
            exact: Some(Exact::new("as it was")),
        },
    });
    fn excerpt<T>(words: &str, kind: SearchKind, item: impl Fn(u64) -> T) -> Excerpt<T> {
        let count = count(words, Some(kind));
        Excerpt {
            items: (0..count.min(10)).map(item).collect(),
            total: (words != "不数数").then_some(count as u32),
        }
    }
    let mut order = vec![
        SearchKind::Songs,
        SearchKind::Playlists,
        SearchKind::Albums,
        SearchKind::Artists,
        SearchKind::Podcasts,
        SearchKind::Episodes,
        SearchKind::Users,
    ];
    let first = if words.contains("播客") {
        SearchKind::Podcasts
    } else if words.contains("专辑") {
        SearchKind::Albums
    } else if words.contains("歌单") {
        SearchKind::Playlists
    } else {
        SearchKind::Songs
    };
    order.sort_by_key(|kind| *kind != first);
    order.retain(|kind| count(&words, Some(*kind)) > 0);
    let best = match first {
        _ if order.len() < 7 || words.contains("Mono") => None,
        SearchKind::Podcasts => Some(BestMatch::Podcast(podcast(2))),
        SearchKind::Albums => Some(BestMatch::Album(album(seed))),
        SearchKind::Playlists => Some(BestMatch::Playlist(playlist(&words, 0))),
        _ => Some(BestMatch::Artist(artist(&words, 0))),
    };
    SearchOverview {
        corrected,
        best,
        songs: excerpt(&words, SearchKind::Songs, |place| song(seed, place)),
        playlists: excerpt(&words, SearchKind::Playlists, |place| {
            playlist(&words, place)
        }),
        albums: excerpt(&words, SearchKind::Albums, |place| album(seed + place * 5)),
        artists: excerpt(&words, SearchKind::Artists, |place| artist(&words, place)),
        podcasts: excerpt(&words, SearchKind::Podcasts, podcast),
        episodes: excerpt(&words, SearchKind::Episodes, |place| episode(seed, place)),
        users: excerpt(&words, SearchKind::Users, |place| {
            people::search(&words, place, people)
        }),
        order,
    }
}

fn page<T>(
    query: &SearchQuery,
    kind: Option<SearchKind>,
    from: Option<&Cursor>,
    size: usize,
    item: impl Fn(&str, u64, u64) -> T,
) -> Page<T> {
    let words = meant(query);
    let seed = seed(&words);
    let places: Vec<u64> = (0..count(&words, kind)).collect();
    let page = albums::paged(places, from, size);
    Page {
        items: (page.items.into_iter())
            .map(|place| item(&words, seed, place))
            .collect(),
        total: page.total.filter(|_| &*words != "不数数"),
        next: page.next,
    }
}

/// If the query starts with the title of a song, the first results are songs with
/// that title.
pub fn songs(query: &SearchQuery, from: Option<&Cursor>) -> Page<Song> {
    let kind = Some(SearchKind::Songs);
    let same = catalogue::titled(&query.words);
    page(query, kind, from, 30, |_, seed, place| {
        let same = same.get(place as usize).cloned();
        same.unwrap_or_else(|| song(seed, place))
    })
}

pub fn lyrics(query: &SearchQuery, from: Option<&Cursor>) -> Page<LyricMatch> {
    page(query, None, from, 10, lyric)
}

pub fn playlists(query: &SearchQuery, from: Option<&Cursor>) -> Page<PlaylistSummary> {
    let kind = Some(SearchKind::Playlists);
    page(query, kind, from, 20, |words, _, place| {
        playlist(words, place)
    })
}

pub fn albums(query: &SearchQuery, from: Option<&Cursor>) -> Page<AlbumSummary> {
    let kind = Some(SearchKind::Albums);
    page(query, kind, from, 20, |_, seed, place| {
        album(seed + place * 5)
    })
}

pub fn artists(query: &SearchQuery, from: Option<&Cursor>) -> Page<ArtistSummary> {
    let kind = Some(SearchKind::Artists);
    page(query, kind, from, 20, |words, _, place| {
        artist(words, place)
    })
}

pub fn podcasts(query: &SearchQuery, from: Option<&Cursor>) -> Page<PodcastSummary> {
    let kind = Some(SearchKind::Podcasts);
    page(query, kind, from, 20, |_, _, place| podcast(place))
}

pub fn episodes(query: &SearchQuery, from: Option<&Cursor>) -> Page<Episode> {
    let kind = Some(SearchKind::Episodes);
    page(query, kind, from, 10, |_, seed, place| episode(seed, place))
}

pub fn users(query: &SearchQuery, from: Option<&Cursor>, people: &Kept<UserId>) -> Page<Person> {
    let kind = Some(SearchKind::Users);
    page(query, kind, from, 20, |words, _, place| {
        people::search(words, place, people)
    })
}
