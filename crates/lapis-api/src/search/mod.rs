//! Finding things by words.

mod overview;

use std::{collections::HashMap, ops::Range, sync::Arc};

use lapis_model::{
    AlbumSummary, Answer, ArtistSummary, Cursor, Episode, Exact, HotMark, HotSearch, LyricMatch,
    Page, Person, PlaylistSummary, PodcastSummary, Result, Search, SearchOverview, SearchQuery,
    Song, Suggestion, Suggestions,
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Deserializer, value::RawValue};

use self::overview::Info;
use crate::{
    Api,
    client::Client,
    params::Params,
    records::{
        albums::AlbumRecord,
        artists::ArtistRecord,
        json::{List, loose, optional_number},
        pages,
        playlists::PlaylistRecord,
        podcasts::{EpisodeRecord, PodcastRecord},
        songs::{EitherSong, SongRecord},
        users::UserRecord,
    },
    transport::Request,
};

impl Search for Api {
    fn hot_searches(&self) -> Answer<Vec<HotSearch>> {
        self.run(Client::hot_searches)
    }

    fn suggestions(&self, typed: Arc<str>) -> Answer<Suggestions> {
        self.run(move |client| client.suggestions(typed))
    }

    fn search(&self, query: SearchQuery) -> Answer<SearchOverview> {
        self.run(move |client| client.search(query))
    }

    fn search_songs(&self, query: SearchQuery, from: Option<Cursor>) -> Answer<Page<Song>> {
        self.run(move |client| client.search_songs(query, from))
    }

    fn search_lyrics(&self, query: SearchQuery, from: Option<Cursor>) -> Answer<Page<LyricMatch>> {
        self.run(move |client| client.search_lyrics(query, from))
    }

    fn search_playlists(
        &self,
        query: SearchQuery,
        from: Option<Cursor>,
    ) -> Answer<Page<PlaylistSummary>> {
        self.run(move |client| client.search_playlists(query, from))
    }

    fn search_albums(
        &self,
        query: SearchQuery,
        from: Option<Cursor>,
    ) -> Answer<Page<AlbumSummary>> {
        self.run(move |client| client.search_albums(query, from))
    }

    fn search_artists(
        &self,
        query: SearchQuery,
        from: Option<Cursor>,
    ) -> Answer<Page<ArtistSummary>> {
        self.run(move |client| client.search_artists(query, from))
    }

    fn search_podcasts(
        &self,
        query: SearchQuery,
        from: Option<Cursor>,
    ) -> Answer<Page<PodcastSummary>> {
        self.run(move |client| client.search_podcasts(query, from))
    }

    fn search_episodes(&self, query: SearchQuery, from: Option<Cursor>) -> Answer<Page<Episode>> {
        self.run(move |client| client.search_episodes(query, from))
    }

    fn search_users(&self, query: SearchQuery, from: Option<Cursor>) -> Answer<Page<Person>> {
        self.run(move |client| client.search_users(query, from))
    }
}

// As many as the service's own client asks for at once.
const PER_PAGE: usize = 10;
const PEOPLE_PER_PAGE: usize = 20;

/// How a search was started: by typing. The service has names for other ways,
/// too, which this client does not tell apart.
const CHANNEL: &str = "typing";

#[derive(Deserialize)]
struct HotReply {
    data: HotData,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HotData {
    #[serde(default, deserialize_with = "loose")]
    tab_info: HotTabs,
    #[serde(default, deserialize_with = "loose")]
    item_info: HotItems,
    /// By the id of the chart; only the first ones come along.
    #[serde(default, deserialize_with = "loose")]
    items: HashMap<String, List<HotRecord>>,
}

#[derive(Default, Deserialize)]
struct HotTabs {
    #[serde(default)]
    list: List<HotTab>,
}

#[derive(Deserialize)]
struct HotTab {
    id: String,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HotItems {
    #[serde(default)]
    item_list: List<HotRecord>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HotRecord {
    search_word: Arc<str>,
    #[serde(default, deserialize_with = "loose")]
    icon_type: i64,
}

impl HotRecord {
    fn mark(&self) -> Option<HotMark> {
        Some(match self.icon_type {
            1 => HotMark::Hot,
            2 => HotMark::New,
            3 => HotMark::Recommended,
            4 => HotMark::Blazing,
            5 => HotMark::Rising,
            7 => HotMark::Advert,
            _ => return None,
        })
    }
}

#[derive(Deserialize)]
struct SuggestReply {
    data: SuggestData,
}

#[derive(Deserialize)]
struct SuggestData {
    #[serde(default)]
    suggests: List<SuggestRecord>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SuggestRecord {
    keyword: Arc<str>,
    /// JSON inside of text.
    #[serde(default, deserialize_with = "loose")]
    high_light_info: String,
    /// What the words name, for some of the first ones.
    #[serde(default, deserialize_with = "loose")]
    related_resource: Option<Resource<Info>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Piece {
    text: String,
    #[serde(default)]
    high_lighted: bool,
}

/// The newer endpoints answer with `data`, the older ones with `result`. What is
/// in there has names of its own at every endpoint.
#[derive(Deserialize)]
struct PageReply<'a> {
    #[serde(borrow)]
    data: Option<Fields<'a>>,
    #[serde(borrow)]
    result: Option<Fields<'a>>,
}

type Fields<'a> = HashMap<String, &'a RawValue>;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Resource<T> {
    base_info: T,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SongInfo {
    simple_song_data: SongRecord,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LyricRecord {
    song: EitherSong,
    /// The part of a line that has to do with the words.
    #[serde(default, deserialize_with = "loose")]
    highlight_text: String,
    /// The lines around it.
    #[serde(default, deserialize_with = "loose")]
    matched_lyric: String,
    /// All of them.
    #[serde(default, deserialize_with = "loose")]
    lyric: String,
}

impl LyricRecord {
    /// The line that was found, or else the first one.
    fn line(&self) -> Arc<str> {
        let mut lines = self
            .matched_lyric
            .lines()
            .chain(self.lyric.lines())
            .map(str::trim)
            .filter(|line| !line.is_empty());
        let first = lines.clone().next();
        lines
            .find(|line| line.contains(self.highlight_text.trim()))
            .or(first)
            .unwrap_or_default()
            .into()
    }
}

/// Where the marked pieces are in `words`; nowhere if they are not from there.
fn hits(words: &str, pieces: &str) -> Vec<Range<usize>> {
    let pieces: Vec<Piece> = serde_json::from_str(pieces).unwrap_or_default();
    let mut hits: Vec<Range<usize>> = Vec::new();
    let mut at = 0;
    for piece in pieces {
        if !words[at..].starts_with(&piece.text) {
            return Vec::new();
        }
        let end = at + piece.text.len();
        if piece.high_lighted && end > at {
            match hits.last_mut() {
                Some(last) if last.end == at => last.end = end,
                _ => hits.push(at..end),
            }
        }
        at = end;
    }
    hits
}

/// How the search was started: the other way of naming it is for who turned a
/// correction down.
fn channel(query: &SearchQuery) -> &str {
    query.exact.as_ref().map_or(CHANNEL, Exact::as_str)
}

/// What the newer endpoints take.
fn words(query: &SearchQuery, limit: usize, offset: u32) -> Params {
    Params::default()
        .with("keyword", &*query.words)
        .with("scene", "normal")
        .with("limit", limit)
        .with("offset", offset)
}

/// What the older endpoints take.
fn old_words(query: &SearchQuery, limit: usize, offset: u32) -> Params {
    Params::default()
        .with("s", &*query.words)
        .with("limit", limit)
        .with("offset", offset)
        .with("queryCorrect", query.exact.is_none())
}

fn turn<T, U>(page: Page<T>, items: impl FnOnce(Vec<T>) -> Vec<U>) -> Page<U> {
    Page {
        items: items(page.items),
        total: page.total,
        next: page.next,
    }
}

impl Client {
    async fn hot_searches(self: Arc<Self>) -> Result<Vec<HotSearch>> {
        let request = Request::new("/api/search/pc/chart/list", Params::default());
        let mut data = self.ask::<HotReply>(&request).await?.data;
        let first = data.tab_info.list.items.first();
        let words = first
            .and_then(|tab| data.items.remove(&tab.id))
            .unwrap_or(data.item_info.item_list)
            .usable(request.label())?;
        Ok(words
            .into_iter()
            .filter(|record| !record.search_word.is_empty())
            .map(|record| HotSearch {
                mark: record.mark(),
                words: record.search_word,
            })
            .collect())
    }

    async fn suggestions(self: Arc<Self>, typed: Arc<str>) -> Result<Suggestions> {
        let mut found = Suggestions::default();
        if typed.trim().is_empty() {
            return Ok(found);
        }
        let request = Request::new(
            "/api/search/pc/suggest/keyword/get",
            Params::default().with("keyword", &*typed),
        );
        let data = self.ask::<SuggestReply>(&request).await?.data;
        let records = data.suggests.usable(request.label())?;

        for record in records {
            let named = record.related_resource;
            if let Some(named) = named.and_then(|named| self.best_match(named.base_info)) {
                found.direct.push(named);
                continue;
            }
            // What stands for a song can repeat the words of another one.
            let known = found.words.iter().any(|old| old.words == record.keyword);
            if !known && !record.keyword.is_empty() {
                found.words.push(Suggestion {
                    hits: hits(&record.keyword, &record.high_light_info),
                    words: record.keyword,
                });
            }
        }
        Ok(found)
    }

    async fn search_songs(
        self: Arc<Self>,
        query: SearchQuery,
        from: Option<Cursor>,
    ) -> Result<Page<Song>> {
        let offset = pages::offset(from.as_ref())?;
        let request = Request::new(
            "/api/search/song/list/page",
            words(&query, PER_PAGE, offset)
                .with("needCorrect", query.exact.is_none())
                .with("channel", channel(&query)),
        );
        let page = self
            .find::<Resource<SongInfo>>(&request, offset, "resources", "totalCount")
            .await?;
        Ok(turn(page, |songs| {
            let songs = songs
                .into_iter()
                .map(|song| song.base_info.simple_song_data);
            self.songs_from(songs.collect(), List::default())
        }))
    }

    async fn search_lyrics(
        self: Arc<Self>,
        query: SearchQuery,
        from: Option<Cursor>,
    ) -> Result<Page<LyricMatch>> {
        let offset = pages::offset(from.as_ref())?;
        let request = Request::new(
            "/api/search/resource/lyric",
            words(&query, PER_PAGE, offset),
        );
        let page = self
            .find::<LyricRecord>(&request, offset, "resources", "totalCount")
            .await?;
        Ok(turn(page, |records| {
            let records = records.into_iter().map(|record| {
                let line = record.line();
                (record.song, line)
            });
            self.songs_with(records)
                .map(|(song, line)| LyricMatch { song, line })
                .collect()
        }))
    }

    async fn search_playlists(
        self: Arc<Self>,
        query: SearchQuery,
        from: Option<Cursor>,
    ) -> Result<Page<PlaylistSummary>> {
        let offset = pages::offset(from.as_ref())?;
        let request = Request::new(
            "/api/v1/search/playlist/get",
            old_words(&query, PER_PAGE, offset),
        );
        let page = self
            .find::<PlaylistRecord>(&request, offset, "playlists", "playlistCount")
            .await?;
        Ok(turn(page, |playlists| self.playlists_from(playlists)))
    }

    async fn search_albums(
        self: Arc<Self>,
        query: SearchQuery,
        from: Option<Cursor>,
    ) -> Result<Page<AlbumSummary>> {
        let offset = pages::offset(from.as_ref())?;
        let request = Request::new(
            "/api/v1/search/album/get",
            old_words(&query, PER_PAGE, offset),
        );
        let page = self
            .find::<AlbumRecord>(&request, offset, "albums", "albumCount")
            .await?;
        Ok(turn(page, album_summaries))
    }

    async fn search_artists(
        self: Arc<Self>,
        query: SearchQuery,
        from: Option<Cursor>,
    ) -> Result<Page<ArtistSummary>> {
        let offset = pages::offset(from.as_ref())?;
        let request = Request::new(
            "/api/v1/search/artist/get",
            old_words(&query, PEOPLE_PER_PAGE, offset),
        );
        let page = self
            .find::<ArtistRecord>(&request, offset, "artists", "artistCount")
            .await?;
        Ok(turn(page, artist_summaries))
    }

    async fn search_podcasts(
        self: Arc<Self>,
        query: SearchQuery,
        from: Option<Cursor>,
    ) -> Result<Page<PodcastSummary>> {
        let offset = pages::offset(from.as_ref())?;
        let request = Request::new("/api/search/voicelist/get", words(&query, PER_PAGE, offset));
        let page = self
            .find::<Resource<PodcastRecord>>(&request, offset, "resources", "totalCount")
            .await?;
        Ok(turn(page, |podcasts| {
            podcasts
                .into_iter()
                .map(|podcast| podcast.base_info.into_summary())
                .collect()
        }))
    }

    async fn search_episodes(
        self: Arc<Self>,
        query: SearchQuery,
        from: Option<Cursor>,
    ) -> Result<Page<Episode>> {
        let offset = pages::offset(from.as_ref())?;
        let request = Request::new("/api/search/voice/get", words(&query, PER_PAGE, offset));
        let page = self
            .find::<Resource<EpisodeRecord>>(&request, offset, "resources", "totalCount")
            .await?;
        Ok(turn(page, |episodes| {
            self.episodes_from(episodes.into_iter().map(|e| e.base_info).collect())
        }))
    }

    async fn search_users(
        self: Arc<Self>,
        query: SearchQuery,
        from: Option<Cursor>,
    ) -> Result<Page<Person>> {
        let offset = pages::offset(from.as_ref())?;
        let request = Request::new(
            "/api/v1/search/user/get",
            old_words(&query, PEOPLE_PER_PAGE, offset),
        );
        let page = self
            .find::<UserRecord>(&request, offset, "userprofiles", "userprofileCount")
            .await?;
        Ok(turn(page, people))
    }

    /// Asks for the records behind the first `offset` ones. `items` and `total`
    /// are what the endpoint calls them and the number of all there are.
    async fn find<T: DeserializeOwned>(
        self: &Arc<Self>,
        request: &Request,
        offset: u32,
        items: &str,
        total: &str,
    ) -> Result<Page<T>> {
        let reply = self.call(request).await?.accept()?;
        let reply: PageReply = reply.read()?;
        let fields = reply.data.or(reply.result).unwrap_or_default();
        let field = |name: &str| fields.get(name).map(|value| value.get());

        let list: List<T> = field(items)
            .and_then(|list| serde_json::from_str(list).ok())
            .unwrap_or_default();
        let received = list.received();
        let total = field(total)
            .and_then(|total| optional_number(&mut Deserializer::from_str(total)).ok())
            .flatten()
            .and_then(|total| u32::try_from(total).ok());
        // Not every endpoint tells, and `more` can be false where there is more.
        let more = field("hasMore")
            .and_then(|more| serde_json::from_str(more).ok())
            .unwrap_or_else(|| {
                total.is_some_and(|total| offset as usize + received < total as usize)
            });
        let items = list.usable(request.label())?;
        Ok(pages::page(items, offset, received, more, total))
    }
}

fn album_summaries(albums: Vec<AlbumRecord>) -> Vec<AlbumSummary> {
    let albums = albums.into_iter().filter(|album| album.id != 0);
    albums.map(AlbumRecord::into_summary).collect()
}

fn artist_summaries(artists: Vec<ArtistRecord>) -> Vec<ArtistSummary> {
    let artists = artists.into_iter().filter(|artist| artist.id != 0);
    artists.map(ArtistRecord::into_summary).collect()
}

fn people(users: Vec<UserRecord>) -> Vec<Person> {
    users
        .into_iter()
        .filter_map(UserRecord::into_person)
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    #[test]
    fn marked_pieces_become_places_in_the_words() {
        let at = |pieces: Value| hits("晴天 live", &pieces.to_string());
        assert_eq!(
            at(json!([
                {"text": "晴", "highLighted": true}, {"text": "天", "highLighted": true},
                {"text": " li", "highLighted": false}, {"text": "ve", "highLighted": true},
            ])),
            [0..6, 9..11]
        );
        // The rest has no marks.
        assert_eq!(
            at(json!([
                {"text": "晴", "highLighted": true}, {"text": "天"},
                {"text": " ", "highLighted": true},
            ])),
            [0..3, 6..7]
        );
        let none: [Range<usize>; 0] = [];
        assert_eq!(at(json!([{"text": "雨", "highLighted": true}])), none);
        assert_eq!(at(json!([{"words": "晴"}])), none);
        assert_eq!(hits("晴天", ""), none);
    }

    #[test]
    fn a_match_is_shown_with_the_line_that_was_found() {
        for (record, line) in [
            (
                r#"{"song":{"id":1},"highlightText":"b","matchedLyric":"a\n b c \nd"}"#,
                "b c",
            ),
            (
                r#"{"song":{"id":1},"highlightText":"b","matchedLyric":{},"lyric":"a\nb"}"#,
                "b",
            ),
            (r#"{"song":{"id":1},"lyric":"\na\nb"}"#, "a"),
            (r#"{"song":{"id":1}}"#, ""),
        ] {
            let record: LyricRecord = serde_json::from_str(record).expect("a record");
            assert_eq!(&*record.line(), line);
        }
    }
}
