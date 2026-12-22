//! What hearing an episode takes that hearing a song does not.

use std::sync::Arc;

use futures_util::future::try_join;
use lapis_model::{EpisodeId, Error, ErrorKind, Result, SongId};
use serde::Deserialize;

use crate::{
    client::Client,
    params::Params,
    records::{
        json::{List, loose, text},
        podcasts::EpisodeRecord,
    },
    transport::Request,
};

/// Whether the account may hear an episode.
pub struct PlayCheck {
    pub can_play: bool,
    /// Why not, in the service's words.
    pub notice: Option<Arc<str>>,
}

#[derive(Deserialize)]
struct CheckReply {
    #[serde(default, deserialize_with = "loose")]
    data: CheckRecord,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CheckRecord {
    #[serde(default, deserialize_with = "loose")]
    can_play: Option<bool>,
    #[serde(default, deserialize_with = "loose")]
    cannot_play_reason: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    fee_configs: List<FeeRecord>,
}

/// One way to pay for it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FeeRecord {
    #[serde(default, deserialize_with = "loose")]
    guide_text: Option<Arc<str>>,
}

impl Client {
    pub async fn may_play(self: &Arc<Self>, id: EpisodeId) -> Result<PlayCheck> {
        let request = Request::new(
            "/api/dj/play/url/check",
            Params::default().with("voiceId", id.to_string()),
        );
        let CheckRecord {
            can_play,
            cannot_play_reason,
            fee_configs,
        } = self.ask::<CheckReply>(&request).await?.data;
        let offers = fee_configs.items.into_iter();
        Ok(PlayCheck {
            // Asking for the sound itself settles what this does not say.
            can_play: can_play.unwrap_or(true),
            notice: text(cannot_play_reason)
                .or_else(|| offers.filter_map(|offer| text(offer.guide_text)).next()),
        })
    }

    /// What to ask for to hear an episode, once it is known that it may be.
    pub async fn episode_sound(self: &Arc<Self>, id: EpisodeId) -> Result<SongId> {
        let known = self.state().catalogue.sounds.get(&id).copied();
        let sound = async {
            match known {
                Some(sound) => Ok(sound),
                None => sound_of(&self.episode_record(id).await?),
            }
        };
        let (check, sound) = try_join(self.may_play(id), sound).await?;
        self.state().catalogue.sounds.insert(id, sound);
        if check.can_play {
            return Ok(sound);
        }
        let error = Error::new(ErrorKind::Denied, "the account may not hear the episode");
        Err(match check.notice {
            Some(notice) => error.with_notice(notice),
            None => error,
        })
    }
}

pub fn sound_of(record: &EpisodeRecord) -> Result<SongId> {
    record
        .sound()
        .ok_or_else(|| Error::new(ErrorKind::Protocol, "an episode without a sound"))
}
