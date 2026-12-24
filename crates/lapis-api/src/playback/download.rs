//! Gets the URL of a file to download, and the metadata to write into it.

use std::sync::Arc;

use lapis_model::{Download, Error, ErrorKind, Label, Quality, Result, SongId, Track};
use serde::Deserialize;

use super::{episodes::sound_of, local_file, media::MediaRecord};
use crate::{
    client::Client,
    params::Params,
    records::{
        access::{FEE_ALBUM, is_sealed, quality_name},
        podcasts::EpisodeRecord,
    },
    refusal,
    transport::Request,
};

/// Codes with a special meaning here. Those without a comment mean that
/// something went wrong in the service.
const KNOWN: [(i64, ErrorKind); 8] = [
    // The monthly limit for downloads in high quality, and for all downloads.
    (-103, ErrorKind::Limit),
    (-110, ErrorKind::Limit),
    // Payment required: for a song or its album, for an episode through a
    // membership, or for a single episode.
    (-105, ErrorKind::Denied),
    (-130, ErrorKind::Denied),
    (-140, ErrorKind::Denied),
    // Available for streaming only.
    (-145, ErrorKind::Refused),
    (-104, ErrorKind::Server),
    (-111, ErrorKind::Server),
];

#[derive(Deserialize)]
struct DownloadReply {
    data: MediaRecord,
}

impl Client {
    pub async fn download(self: Arc<Self>, track: Track, quality: Quality) -> Result<Download> {
        // The label is loaded first, because requesting the URL may count
        // toward the account's monthly limit.
        let (sound, mut label, episode) = match track {
            Track::Song(song) => (song, self.label(song).await?, None),
            Track::Episode(id) => {
                let record = self.episode_record(id).await?;
                (sound_of(&record)?, Label::default(), Some(record))
            }
            Track::File(_) => return Err(local_file()),
        };
        let (asked, immersion) = self.wanted(sound, quality).await?;
        let request = Request::new(
            "/api/song/enhance/download/url/v1",
            Params::default()
                .with("id", sound.to_string())
                .with("level", quality_name(asked))
                .with("immerseType", immersion),
        )
        .once();
        let reply = self.call(&request).await?.accept_change(&KNOWN)?;
        let record = reply.read::<DownloadReply>()?.data;
        let code = record.code();
        if code != refusal::OK {
            let message = record.message.as_deref();
            let mut error = refusal::of_change(request.label(), code, message, &KNOWN);
            // The code for a used-up monthly limit is also returned for songs
            // that were not bought.
            if error.kind == ErrorKind::Limit && record.fee & FEE_ALBUM != 0 && record.payed == 0 {
                error.kind = ErrorKind::Denied;
            }
            return Err(error);
        }

        label.flag = record.flag;
        label.sealed =
            is_sealed(record.flag, record.payed) || episode.as_ref().is_some_and(is_sealed_episode);
        if episode.is_some() {
            label.fee = i32::try_from(record.fee).unwrap_or_default();
        }
        Ok(Download {
            media: record.into_media(track, asked, request.label())?,
            label,
            episode: episode.and_then(|record| record.label()),
        })
    }

    /// Loads the metadata that a song's file contains in addition to the song's
    /// own.
    pub async fn label(self: &Arc<Self>, song: SongId) -> Result<Label> {
        let songs = self.song_records(&[song]).await?.songs;
        songs
            .items
            .iter()
            .find(|record| record.id == song.0)
            .map(|record| record.label())
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "no such song"))
    }
}

/// Applies in addition to [`is_sealed`].
fn is_sealed_episode(record: &EpisodeRecord) -> bool {
    let for_members = record
        .radio
        .as_ref()
        .is_some_and(|podcast| podcast.radio_fee_type == 0 && podcast.fee_scope == 1);
    for_members && record.radio_fee_type != 5 || record.program_fee_type >= 10
}
