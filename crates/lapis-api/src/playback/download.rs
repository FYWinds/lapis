//! Where to get a file to keep, and what to write into it.

use std::sync::Arc;

use lapis_model::{Download, ErrorKind, Label, Quality, Result, SongId, Track};
use serde::Deserialize;

use super::{episodes::sound_of, media::MediaRecord};
use crate::{
    client::Client,
    params::Params,
    records::{
        access::{FEE_ALBUM, is_sealed, quality_name},
        json::List,
        podcasts::EpisodeRecord,
        songs::SongRecord,
    },
    refusal,
    transport::Request,
};

/// Codes with a meaning of their own here. The others that are known say that
/// something broke.
const KNOWN: [(i64, ErrorKind); 8] = [
    // The month's downloads in high quality, and all of them.
    (-103, ErrorKind::Limit),
    (-110, ErrorKind::Limit),
    // To be paid for: a song or its album, an episode by membership or by itself.
    (-105, ErrorKind::Denied),
    (-130, ErrorKind::Denied),
    (-140, ErrorKind::Denied),
    // Only to be listened to.
    (-145, ErrorKind::Refused),
    (-104, ErrorKind::Server),
    (-111, ErrorKind::Server),
];

#[derive(Deserialize)]
struct DownloadReply {
    data: MediaRecord,
}

#[derive(Deserialize)]
struct SongsReply {
    #[serde(default)]
    songs: List<SongRecord>,
}

impl Client {
    pub async fn download(self: Arc<Self>, track: Track, quality: Quality) -> Result<Download> {
        // The label comes first: an address may count against what the account
        // can have in a month.
        let (sound, mut label, episode) = match track {
            Track::Song(song) => (song, self.label(song).await?, None),
            Track::Episode(id) => {
                let record = self.episode_record(id).await?;
                (sound_of(&record)?, Label::default(), Some(record))
            }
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
            // The code for a month used up also answers for what was not bought.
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

    async fn label(self: &Arc<Self>, song: SongId) -> Result<Label> {
        let request = Request::new(
            "/api/v3/song/detail",
            Params::default()
                .with("c", format!(r#"[{{"id":"{song}","v":0}}]"#))
                .with("trialMode", -1),
        );
        let reply: SongsReply = self.ask(&request).await?;
        let songs = reply.songs.usable(request.label())?;
        match songs.iter().find(|record| record.id == song.0) {
            Some(record) => Ok(record.label()),
            None => Err(refusal::of_question(request.label(), 404, None)),
        }
    }
}

/// Besides what holds for every sound.
fn is_sealed_episode(record: &EpisodeRecord) -> bool {
    let for_members = record
        .radio
        .as_ref()
        .is_some_and(|podcast| podcast.radio_fee_type == 0 && podcast.fee_scope == 1);
    for_members && record.radio_fee_type != 5 || record.program_fee_type >= 10
}
