//! Heartbeat mode: recommended songs mixed with liked ones.

use std::sync::Arc;

use lapis_model::{Error, ErrorKind, Pick, Picks, Result, SongId};
use serde::Deserialize;

use super::roam::picked;
use crate::{
    client::Client,
    params::Params,
    records::{
        json::{List, lax, text},
        songs::SongRecord,
    },
    transport::Request,
};

#[derive(Deserialize)]
struct HeartbeatReply {
    #[serde(default)]
    data: List<PickRecord>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PickRecord {
    id: u64,
    alg: Option<Arc<str>>,
    #[serde(default, deserialize_with = "lax")]
    recommended: bool,
    /// Only present for recommended songs.
    song_info: Option<SongRecord>,
}

impl Client {
    pub async fn heartbeat(self: Arc<Self>, seed: SongId) -> Result<Picks> {
        let none = || Error::new(ErrorKind::NotFound, "the account has no liked songs");
        let list = self.liked_list().await?.ok_or_else(none)?;
        let liked = self.clone().liked_songs().await?;
        let first = liked.first().ok_or_else(none)?;
        let request = Request::new(
            "/api/playmode/intelligence/list",
            Params::default()
                .with("playlistId", list.to_string())
                .with("songId", seed.to_string())
                .with("type", "fromPlayOne")
                .with("startMusicId", first.to_string())
                .with("count", liked.len()),
        );
        let reply: HeartbeatReply = self.ask(&request).await?;
        let mut records = reply.data.usable(request.label())?;
        records.retain(|record| record.id != seed.0);

        let details = records
            .iter_mut()
            .filter_map(|record| record.song_info.take())
            .collect();
        let songs = self.songs_from(details, List::default());
        let mut known = songs.iter().peekable();
        let picks = records
            .into_iter()
            .map(|record| {
                let song = SongId(record.id);
                // `songs` has the same order as the records.
                match known.next_if(|known| known.id == song) {
                    Some(known) => picked(known, record.alg, record.recommended),
                    None => Pick {
                        song,
                        play: None,
                        recommended: record.recommended,
                        alg: text(record.alg),
                    },
                }
            })
            .collect();
        Ok(Picks { picks, songs })
    }
}
