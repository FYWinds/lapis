//! What the service suggests.

mod home;

pub use home::Waiting;

use std::{collections::HashMap, sync::Arc};

use lapis_model::{
    Answer, ArtistId, ArtistSummary, Chart, ChartEntry, ChartGroup, DailySong, Discovery,
    DislikeReason, HomeKind, HomeSection, PlaylistId, PlaylistSummary, Result, Song, SongId,
};
use serde::{Deserialize, Deserializer, de::Error as _};
use serde_json::value::RawValue;

use crate::{
    Api,
    client::Client,
    params::Params,
    records::{
        artists::ArtistRecord,
        json::{List, lax, loose, text},
        pictures::picture,
        playlists::PlaylistRecord,
        songs::{EitherSong, OldSongRecord},
    },
    transport::Request,
};

impl Discovery for Api {
    fn daily_songs(&self) -> Answer<Vec<DailySong>> {
        self.run(Client::daily_songs)
    }

    fn home_section(&self, kind: HomeKind) -> Answer<Option<HomeSection>> {
        self.run(move |client| client.home_section(kind))
    }

    fn charts(&self) -> Answer<Vec<ChartGroup>> {
        self.run(Client::charts)
    }

    fn similar_songs(&self, song: SongId) -> Answer<Vec<Song>> {
        self.run(move |client| client.similar_songs(song))
    }

    fn similar_artists(&self, artist: ArtistId) -> Answer<Vec<ArtistSummary>> {
        self.run(move |client| client.similar_artists(artist))
    }

    fn daily_dislike_reasons(&self, song: SongId) -> Answer<Vec<DislikeReason>> {
        self.run(async move |client: Arc<Client>| client.dislike_reasons(DAILY, song).await)
    }

    fn dislike_daily(&self, song: SongId, reason: DislikeReason) -> Answer<Option<DailySong>> {
        self.run(move |client| client.dislike_daily(song, reason))
    }

    fn tagged_playlists(&self, tag: Arc<str>) -> Answer<Vec<PlaylistSummary>> {
        self.run(move |client| client.tagged_playlists(tag))
    }
}

/// Where a disliked song was met.
const DAILY: &str = "DAILY_SONG";
const SIMILAR_ARTISTS: usize = 20;
const TAGGED_PLAYLISTS: usize = 24;

#[derive(Deserialize)]
struct DailyReply {
    data: DailyData,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DailyData {
    #[serde(default)]
    daily_songs: List<DailyRecord>,
    #[serde(default, deserialize_with = "loose")]
    recommend_reasons: List<ReasonOfSong>,
}

/// A song and, among its fields, why it is there.
struct DailyRecord {
    song: EitherSong,
    reason: Option<Arc<str>>,
}

impl<'de> Deserialize<'de> for DailyRecord {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Why {
            #[serde(default, deserialize_with = "loose")]
            recommend_reason: Option<Arc<str>>,
            #[serde(default, deserialize_with = "loose")]
            reason: Option<Arc<str>>,
        }
        // Not flattened: lists inside the song need the text itself to read.
        let record = <&'de RawValue>::deserialize(deserializer)?.get();
        let why: Why = serde_json::from_str(record).map_err(D::Error::custom)?;
        Ok(Self {
            song: serde_json::from_str(record).map_err(D::Error::custom)?,
            reason: text(why.recommend_reason).or(text(why.reason)),
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReasonOfSong {
    song_id: u64,
    reason: Arc<str>,
}

#[derive(Default, Deserialize)]
struct DislikeReply {
    #[serde(default, deserialize_with = "loose")]
    data: Replacement,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Replacement {
    #[serde(default, deserialize_with = "loose")]
    repush_resource: Option<DailyRecord>,
}

#[derive(Deserialize)]
struct ChartsReply {
    data: List<GroupRecord>,
}

#[derive(Deserialize)]
struct GroupRecord {
    #[serde(default, deserialize_with = "lax")]
    name: Arc<str>,
    #[serde(default)]
    list: List<ChartRecord>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChartRecord {
    id: u64,
    name: Arc<str>,
    target_type: Option<String>,
    #[serde(default, deserialize_with = "loose")]
    cover_url: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    first_cover_url: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    update_frequency: Arc<str>,
    #[serde(default, deserialize_with = "loose")]
    track_rank_list: List<RankRecord>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RankRecord {
    track_id: u64,
    rank: u32,
    #[serde(default, deserialize_with = "loose")]
    last_rank: i64,
    #[serde(default, deserialize_with = "lax")]
    song_name: Arc<str>,
    #[serde(default, deserialize_with = "lax")]
    artist_name: Arc<str>,
    cover_img_url: Option<Arc<str>>,
}

impl ChartRecord {
    /// The others are web pages.
    fn is_playlist(&self) -> bool {
        self.target_type
            .as_deref()
            .is_none_or(|target| target == "PLAYLIST")
    }

    fn into_chart(self) -> Chart {
        let top = self.track_rank_list.items.into_iter();
        Chart {
            id: PlaylistId(self.id),
            title: self.name,
            artwork: picture(text(self.cover_url).or(self.first_cover_url)),
            schedule: self.update_frequency,
            top: top
                .map(|entry| ChartEntry {
                    song: SongId(entry.track_id),
                    title: entry.song_name,
                    artists: entry.artist_name,
                    artwork: picture(entry.cover_img_url),
                    rank: entry.rank,
                    last_rank: u32::try_from(entry.last_rank).ok().filter(|&rank| rank > 0),
                })
                .collect(),
        }
    }
}

#[derive(Deserialize)]
struct SimilarReply {
    #[serde(default)]
    songs: List<OldSongRecord>,
}

#[derive(Deserialize)]
struct ArtistsReply {
    #[serde(default)]
    artists: List<ArtistRecord>,
}

#[derive(Deserialize)]
struct TaggedReply {
    #[serde(default)]
    playlists: List<PlaylistRecord>,
}

impl Client {
    async fn daily_songs(self: Arc<Self>) -> Result<Vec<DailySong>> {
        self.state().signed_in()?;
        let request = Request::new(
            "/api/v3/discovery/recommend/songs",
            Params::default().with("limit", 30),
        );
        let DailyData {
            daily_songs,
            recommend_reasons,
        } = self.ask::<DailyReply>(&request).await?.data;
        let mut songs = self.daily_from(daily_songs.usable(request.label())?);
        let mut reasons: HashMap<SongId, Arc<str>> = recommend_reasons
            .items
            .into_iter()
            .map(|reason| (SongId(reason.song_id), reason.reason))
            .collect();
        for song in &mut songs {
            if song.reason.is_none() {
                song.reason = text(reasons.remove(&song.song.id));
            }
        }
        Ok(songs)
    }

    fn daily_from(&self, records: Vec<DailyRecord>) -> Vec<DailySong> {
        let (songs, reasons): (Vec<_>, Vec<_>) = records
            .into_iter()
            .map(|record| (record.song, record.reason))
            .unzip();
        self.songs_from(songs, List::default())
            .into_iter()
            .zip(reasons)
            .map(|(song, reason)| DailySong { song, reason })
            .collect()
    }

    async fn dislike_daily(
        self: Arc<Self>,
        song: SongId,
        reason: DislikeReason,
    ) -> Result<Option<DailySong>> {
        let reply = self.dislike(DAILY, song, None, &reason).await?;
        // It is done, whatever else the answer says.
        let replacement = reply
            .read::<DislikeReply>()
            .unwrap_or_default()
            .data
            .repush_resource;
        Ok(self.daily_from(replacement.into_iter().collect()).pop())
    }

    async fn charts(self: Arc<Self>) -> Result<Vec<ChartGroup>> {
        let request = Request::new("/api/toplist/detail/v2", Params::default());
        let groups = self
            .ask::<ChartsReply>(&request)
            .await?
            .data
            .usable(request.label())?;
        Ok(groups
            .into_iter()
            .map(|group| ChartGroup {
                name: group.name,
                charts: group
                    .list
                    .items
                    .into_iter()
                    .filter(ChartRecord::is_playlist)
                    .map(ChartRecord::into_chart)
                    .collect(),
            })
            .filter(|group| !group.charts.is_empty())
            .collect())
    }

    async fn similar_songs(self: Arc<Self>, song: SongId) -> Result<Vec<Song>> {
        let request = Request::new(
            "/api/v1/discovery/simiSong",
            Params::default().with("songid", song.to_string()),
        );
        let reply: SimilarReply = self.ask(&request).await?;
        let songs = reply.songs.usable(request.label())?;
        Ok(self.songs_from(songs, List::default()))
    }

    async fn similar_artists(self: Arc<Self>, artist: ArtistId) -> Result<Vec<ArtistSummary>> {
        let request = Request::new(
            "/api/discovery/simiArtist",
            Params::default()
                .with("artistid", artist.to_string())
                .with("limit", SIMILAR_ARTISTS)
                .with("offset", 0)
                .with("total", true),
        );
        let reply: ArtistsReply = self.ask(&request).await?;
        let artists = reply.artists.usable(request.label())?;
        Ok(artists
            .into_iter()
            .filter(|artist| artist.id != 0)
            .map(ArtistRecord::into_summary)
            .collect())
    }

    async fn tagged_playlists(self: Arc<Self>, tag: Arc<str>) -> Result<Vec<PlaylistSummary>> {
        let request = Request::new(
            "/api/playlist/category/list",
            Params::default()
                .with("cat", &*tag)
                .with("limit", TAGGED_PLAYLISTS)
                .with("newStyle", true),
        );
        let reply: TaggedReply = self.ask(&request).await?;
        Ok(self.playlists_from(reply.playlists.usable(request.label())?))
    }
}
