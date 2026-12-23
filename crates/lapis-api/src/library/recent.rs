//! The account's play history.

use std::{collections::HashMap, sync::Arc};

use lapis_model::{
    AlbumSummary, DeviceKind, Episode, Played, PlaylistSummary, PodcastSummary, Result, Song,
    SongId,
};
use serde::{
    Deserialize,
    de::{DeserializeOwned, IgnoredAny},
};

use crate::{
    client::Client,
    params::Params,
    records::{
        albums::AlbumRecord,
        devices::device_kind,
        json::{List, loose, optional_number, text},
        playlists::PlaylistRecord,
        podcasts::{EpisodeRecord, PodcastRecord},
    },
    transport::Request,
};

const SONGS: usize = 300;
const LISTS: usize = 100;

#[derive(Deserialize)]
#[serde(bound = "T: DeserializeOwned")]
struct RecentReply<T> {
    data: Recent<T>,
}

#[derive(Deserialize)]
#[serde(bound = "T: DeserializeOwned")]
struct Recent<T> {
    #[serde(default)]
    list: List<PlayedRecord<T>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", bound = "T: DeserializeOwned")]
struct PlayedRecord<T> {
    #[serde(default, deserialize_with = "optional_number")]
    resource_id: Option<u64>,
    #[serde(default, deserialize_with = "loose")]
    play_time: i64,
    data: T,
    #[serde(default, deserialize_with = "loose")]
    os: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    multi_terminal_info: Terminal,
}

#[derive(Default, Deserialize)]
struct Terminal {
    #[serde(default, deserialize_with = "loose")]
    os: Option<Arc<str>>,
}

/// Episodes are nested one level deeper than everything else.
#[derive(Deserialize)]
struct PlayedEpisode {
    #[serde(rename = "pubDJProgramData")]
    episode: EpisodeRecord,
}

impl<T> PlayedRecord<T> {
    fn device(&self) -> Option<DeviceKind> {
        text(self.multi_terminal_info.os.clone())
            .or(text(self.os.clone()))
            .map(|system| device_kind(&system))
    }

    fn played(&self) -> Played<()> {
        Played {
            item: (),
            at: self.play_time,
            device: self.device(),
        }
    }

    fn split(self) -> (Played<()>, T) {
        (self.played(), self.data)
    }
}

impl Client {
    async fn recent<T: DeserializeOwned>(
        self: &Arc<Self>,
        path: &'static str,
        params: Params,
    ) -> Result<Vec<PlayedRecord<T>>> {
        self.signed_in()?;
        let request = Request::new(path, params);
        let reply: RecentReply<T> = self.ask(&request).await?;
        reply.data.list.usable(request.label())
    }

    pub(super) async fn recent_songs(self: Arc<Self>) -> Result<Vec<Played<Song>>> {
        let params = Params::default().with("limit", SONGS);
        let records: Vec<PlayedRecord<Option<IgnoredAny>>> =
            self.recent("/api/play-record/song/list", params).await?;
        // The songs in this answer do not say whether they can be played.
        let ids = records.iter().filter_map(|record| record.resource_id);
        let songs = self.clone().songs(ids.map(SongId).collect()).await?;
        let songs: HashMap<SongId, Song> = songs.into_iter().map(|song| (song.id, song)).collect();
        Ok(records
            .iter()
            .filter_map(|record| {
                let song = songs.get(&SongId(record.resource_id?))?;
                Some(with(record.played(), song.clone()))
            })
            .collect())
    }

    pub(super) async fn recent_playlists(self: Arc<Self>) -> Result<Vec<Played<PlaylistSummary>>> {
        let params = Params::default().with("limit", LISTS);
        let records = self
            .recent::<PlaylistRecord>("/api/play-record/playlist/list", params)
            .await?;
        self.lists().await?;
        let (played, records): (Vec<_>, Vec<_>) =
            records.into_iter().map(PlayedRecord::split).unzip();
        let lists = self.playlists_from(records);
        Ok(played
            .into_iter()
            .zip(lists)
            .map(|(played, list)| with(played, list))
            .collect())
    }

    pub(super) async fn recent_albums(self: Arc<Self>) -> Result<Vec<Played<AlbumSummary>>> {
        let params = Params::default().with("limit", LISTS);
        let records = self
            .recent::<AlbumRecord>("/api/play-record/album/list", params)
            .await?;
        Ok(turn(records, AlbumRecord::into_summary))
    }

    pub(super) async fn recent_podcasts(self: Arc<Self>) -> Result<Vec<Played<PodcastSummary>>> {
        let params = Params::default().with("filterVoiceBook", true);
        let records = self
            .recent::<PodcastRecord>("/api/play-record/djradio/list", params)
            .await?;
        Ok(turn(records, PodcastRecord::into_summary))
    }

    pub(super) async fn recent_episodes(self: Arc<Self>) -> Result<Vec<Played<Episode>>> {
        let user = self.signed_in()?.0.user.id;
        // The only parameter is the user ID, which is sent as the name.
        let params = Params::default().with(user.to_string(), "");
        let records = self
            .recent::<PlayedEpisode>("/api/play-record/voice/list", params)
            .await?;
        let (played, episodes): (Vec<_>, Vec<_>) =
            records.into_iter().map(PlayedRecord::split).unzip();
        let episodes = episodes.into_iter().map(|played| played.episode).collect();
        let episodes = self.episodes_from(episodes);
        Ok(played
            .into_iter()
            .zip(episodes)
            .map(|(played, episode)| with(played, episode))
            .collect())
    }
}

fn turn<T, U>(records: Vec<PlayedRecord<T>>, into: impl Fn(T) -> U) -> Vec<Played<U>> {
    records
        .into_iter()
        .map(PlayedRecord::split)
        .map(|(played, item)| with(played, into(item)))
        .collect()
}

fn with<T>(played: Played<()>, item: T) -> Played<T> {
    Played {
        item,
        at: played.at,
        device: played.device,
    }
}
