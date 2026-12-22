//! Songs the service picks one after another.

use std::{sync::Arc, time::Duration};

use lapis_model::{Pick, Picks, Result, Roamed, Song};
use serde::{Deserialize, Deserializer, de::Error as _};
use serde_json::value::RawValue;

use crate::{
    client::Client,
    params::Params,
    records::{
        json::{List, text},
        songs::OldSongRecord,
    },
    transport::Request,
};

/// What the service calls this place.
pub const PLACE: &str = "PRIVATE_FM";

#[derive(Deserialize)]
struct RoamReply {
    #[serde(default)]
    data: List<RoamRecord>,
}

/// A song with a word on why it was picked.
struct RoamRecord {
    song: OldSongRecord,
    alg: Option<Arc<str>>,
}

impl<'de> Deserialize<'de> for RoamRecord {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Why {
            alg: Option<Arc<str>>,
        }

        // Read twice: lists inside of a flattened struct cannot leave out what
        // is unreadable.
        let raw = <&RawValue>::deserialize(deserializer)?.get();
        Ok(Self {
            song: serde_json::from_str(raw).map_err(D::Error::custom)?,
            alg: serde_json::from_str::<Why>(raw)
                .ok()
                .and_then(|why| why.alg),
        })
    }
}

impl Client {
    pub async fn roam(self: Arc<Self>) -> Result<Picks> {
        let epoch = {
            let state = self.state();
            state.signed_in()?;
            state.epoch
        };
        let first = self.playback.notes().roamed != Some(epoch);
        let request = Request::new(
            "/api/v1/radio/get",
            Params::default().with("imageFm", u8::from(first)),
        );
        let reply: RoamReply = self.ask(&request).await?;
        let records = reply.data.usable(request.label())?;
        self.playback.notes().roamed = Some(epoch);

        let (records, algs): (Vec<_>, Vec<_>) = records
            .into_iter()
            .map(|record| (record.song, record.alg))
            .unzip();
        let songs = self.songs_from(records, List::default());
        let picks = songs
            .iter()
            .zip(algs)
            .map(|(song, alg)| picked(song, alg, true))
            .collect();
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
