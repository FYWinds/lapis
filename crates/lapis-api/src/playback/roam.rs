//! Songs the service picks one after another.

use std::{sync::Arc, time::Duration};

use lapis_model::{Pick, Picks, Result, Roamed, Song, SongId};
use serde::Deserialize;

use crate::{
    client::Client,
    params::{Params, id_list},
    records::{
        json::{List, text},
        songs::SuggestedSong,
    },
    transport::Request,
};

/// What the service calls this place.
pub const PLACE: &str = "PRIVATE_FM";

#[derive(Deserialize)]
struct RoamReply {
    #[serde(default)]
    data: List<SuggestedSong>,
}

impl Client {
    pub async fn roam(self: Arc<Self>, like: Vec<SongId>) -> Result<Picks> {
        let (epoch, first) = {
            let state = self.state();
            state.signed_in()?;
            (state.epoch, !state.known.roamed)
        };
        let mut params = Params::default().with("imageFm", u8::from(first));
        if !like.is_empty() {
            params = params
                .with("mode", "FAMILIAR")
                .with("sourceIds", id_list(like));
        }
        let request = Request::new("/api/v1/radio/get", params);
        let reply: RoamReply = self.ask(&request).await?;
        let records = reply.data.usable(request.label())?;
        {
            let mut state = self.state();
            state.known.roamed |= state.epoch == epoch;
        }

        let records = records.into_iter().map(|record| (record.song, record.alg));
        let (picks, songs) = self
            .songs_with(records)
            .map(|(song, alg)| (picked(&song, alg, true), song))
            .unzip();
        Ok(Picks { picks, songs })
    }

    pub async fn skip_roamed(self: Arc<Self>, skipped: Roamed, listened: Duration) -> Result<()> {
        let request = Request::new(
            "/api/v1/radio/skip",
            Params::default()
                .with("alg", skipped.alg.as_deref().unwrap_or_default())
                .with("songId", skipped.song.to_string())
                .with("time", listened.as_secs()),
        );
        self.change(request, &[]).await.map(drop)
    }
}

pub fn picked(song: &Song, alg: Option<Arc<str>>, recommended: bool) -> Pick {
    Pick {
        song: song.id,
        play: Some(song.access.play),
        recommended,
        alg: text(alg),
    }
}
