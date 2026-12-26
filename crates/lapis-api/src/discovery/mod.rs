//! Recommendations, charts and similar content.

mod daily;
mod home;

pub use home::Waiting;

use std::{collections::HashMap, sync::Arc};

use jiff::civil::Date;
use lapis_model::{
    Answer, ArtistId, ArtistSummary, Chart, ChartEntry, ChartGroup, DailySong, Discovery,
    DislikeReason, HomeKind, HomeSection, LastRank, MetIn, PlaylistId, PlaylistSummary, Result,
    Song, SongId, Style, StyleDaily, StyleGroup,
};
use serde::Deserialize;

use crate::{
    Api,
    client::Client,
    params::Params,
    records::{
        artists::ArtistRecord,
        json::{List, lax, loose, text},
        pictures::picture,
        playlists::PlaylistRecord,
        songs::{SongRecord, SuggestedSong},
    },
    transport::Request,
};

impl Discovery for Api {
    fn daily_songs(&self) -> Answer<Vec<DailySong>> {
        self.run(Client::daily_songs)
    }

    fn past_days(&self) -> Answer<Vec<Date>> {
        self.run(Client::past_days)
    }

    fn past_daily(&self, day: Date) -> Answer<Vec<DailySong>> {
        self.run(move |client| client.past_daily(day))
    }

    fn daily_styles(&self) -> Answer<Vec<StyleGroup>> {
        self.run(Client::daily_styles)
    }

    fn style_daily(&self) -> Answer<StyleDaily> {
        self.run(Client::style_daily)
    }

    fn set_daily_style(&self, style: Style) -> Answer<()> {
        self.carry_out(move |client| client.set_daily_style(style))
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

    fn tagged_playlists(&self, tag: Arc<str>) -> Answer<Vec<PlaylistSummary>> {
        self.run(move |client| client.tagged_playlists(tag))
    }
}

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
    daily_songs: List<SuggestedSong>,
    #[serde(default, deserialize_with = "loose")]
    recommend_reasons: List<ReasonOfSong>,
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
    repush_resource: Option<SuggestedSong>,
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
    /// Other charts are web pages.
    fn is_playlist(&self) -> bool {
        self.target_type
            .as_deref()
            .is_none_or(|target| target == "PLAYLIST")
    }

    fn into_chart(self) -> Chart {
        let top = self.track_rank_list.items;
        // Zero means that the song was not on the chart before, or that the
        // chart does not provide previous positions.
        let tells = top.iter().any(|entry| entry.last_rank > 0);
        Chart {
            id: PlaylistId(self.id),
            title: self.name,
            artwork: picture(text(self.cover_url).or(self.first_cover_url)),
            schedule: self.update_frequency,
            top: top
                .into_iter()
                .map(|entry| ChartEntry {
                    song: SongId(entry.track_id),
                    title: entry.song_name,
                    artists: entry.artist_name,
                    artwork: picture(entry.cover_img_url),
                    rank: entry.rank,
                    last_rank: match u32::try_from(entry.last_rank) {
                        Ok(rank @ 1..) => LastRank::At(rank),
                        _ if tells => LastRank::New,
                        _ => LastRank::Unknown,
                    },
                })
                .collect(),
        }
    }
}

#[derive(Deserialize)]
struct SimilarReply {
    #[serde(default)]
    songs: List<SongRecord>,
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
        self.signed_in()?;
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

    fn daily_from(&self, records: Vec<SuggestedSong>) -> Vec<DailySong> {
        let records = records.into_iter();
        self.songs_with(records.map(|record| (record.song, (record.alg, record.reason))))
            .map(|(song, (alg, reason))| DailySong { song, reason, alg })
            .collect()
    }

    pub async fn dislike_daily(
        self: Arc<Self>,
        song: SongId,
        met: MetIn,
        alg: Option<Arc<str>>,
        reason: DislikeReason,
    ) -> Result<Option<DailySong>> {
        let reply = self.dislike(met, song, alg.as_deref(), &reason).await?;
        // The dislike was saved, whatever else the answer says.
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
                    .readable(request.label())
                    .0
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
