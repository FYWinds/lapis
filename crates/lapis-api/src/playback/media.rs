//! Gets the URL of a track's audio.

use std::{sync::Arc, time::Duration};

use lapis_model::{
    Error, ErrorKind, Media, MediaRequest, Quality, Result, Scene, SongId, Track, Trial,
};
use serde::Deserialize;

use super::{local_file, scene_number};
use crate::{
    client::Client,
    known::Terms,
    params::{Params, id_list},
    records::{
        access::{is_special, quality_name, quality_named, quality_to_ask},
        files::{container, encrypted},
        json::{Code, lax, loose},
    },
    refusal,
    transport::Request,
};

/// Returned for songs that have to be bought first.
const NOT_BOUGHT: i64 = -110;

/// How long URLs stay valid if the answer does not say.
const VALID_FOR: Duration = Duration::from_secs(1200);

#[derive(Deserialize)]
struct MediaReply {
    data: Vec<MediaRecord>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaRecord {
    #[serde(default)]
    code: Code,
    url: Option<String>,
    md5: Option<String>,
    level: Option<String>,
    #[serde(rename = "type")]
    container: Option<String>,
    #[serde(default, deserialize_with = "lax")]
    size: u64,
    /// Milliseconds.
    #[serde(default, deserialize_with = "lax")]
    time: u64,
    #[serde(default, deserialize_with = "lax")]
    br: u32,
    gain: Option<f32>,
    peak: Option<f32>,
    /// Seconds.
    #[serde(default, deserialize_with = "lax")]
    expi: u64,
    free_trial_info: Option<Excerpt>,
    pub message: Option<String>,
    #[serde(default, deserialize_with = "loose")]
    pub fee: i64,
    #[serde(default, deserialize_with = "loose")]
    pub payed: i64,
    #[serde(default, deserialize_with = "loose")]
    pub flag: i64,
    #[serde(default, deserialize_with = "loose")]
    right_source: i64,
}

/// Position in the whole song, in seconds.
#[derive(Deserialize)]
struct Excerpt {
    start: f64,
    end: f64,
}

impl Client {
    pub async fn media(self: Arc<Self>, wanted: MediaRequest) -> Result<Media> {
        let MediaRequest {
            track,
            quality,
            scene,
        } = wanted;
        let (song, scene) = match track {
            Track::Song(song) => (song, scene),
            Track::Episode(id) => (self.episode_sound(id).await?, Scene::Elsewhere),
            Track::File(_) => return Err(local_file()),
        };
        // The other scenes require an account.
        let scene = match self.state().account() {
            Some(_) => scene,
            None => Scene::Elsewhere,
        };
        let (asked, immersion) = self.wanted(song, quality).await?;
        let request = Request::new(
            "/api/song/enhance/player/url/v1",
            Params::default()
                .with("ids", id_list([song]))
                .with("level", quality_name(asked))
                .with("immerseType", immersion)
                .with("encodeType", "mp3")
                .with("trialMode", scene_number(scene)),
        );
        let reply: MediaReply = self.ask(&request).await?;
        let record = reply.data.into_iter().next().ok_or_else(|| {
            let detail = format!("{}: no answer for the song", request.label());
            Error::new(ErrorKind::Protocol, detail)
        })?;
        let terms = Terms {
            fee: record.fee,
            right_source: record.right_source,
        };
        self.state().catalogue.songs.entry(song).or_default().terms = Some(terms);
        let code = record.code();
        if code != refusal::OK {
            let message = record.message.as_deref();
            let mut error = refusal::of_question(request.label(), code, message);
            // For a song, "not found" means that this account gets no URL: the
            // service also returns it for songs that exist.
            if error.kind == ErrorKind::NotFound || code == NOT_BOUGHT {
                error.kind = ErrorKind::Denied;
            }
            return Err(error);
        }
        let media = record.into_media(track, asked, request.label())?;
        // For these qualities the official client takes the lossless file and
        // does the processing itself. It reports the selected quality as
        // played.
        let is_made_up_for = matches!(asked, Quality::JyEffect | Quality::JyMaster)
            && media.quality == Quality::Lossless;
        let mut state = self.state();
        state.catalogue.songs.entry(song).or_default().asked = is_made_up_for.then_some(asked);
        Ok(media)
    }

    /// Returns the quality to request, and the format for surround sound.
    pub async fn wanted(
        self: &Arc<Self>,
        song: SongId,
        quality: Quality,
    ) -> Result<(Quality, &'static str)> {
        let flags = if is_special(quality) {
            self.flags(song).await?
        } else {
            0
        };
        // Surround sound has one format for two channels and others for more.
        // Every device can play two channels.
        let immersion = if quality == Quality::Sky {
            "ste"
        } else {
            "c51"
        };
        Ok((quality_to_ask(quality, flags), immersion))
    }

    /// Returns the flags that contain a song's special qualities.
    async fn flags(self: &Arc<Self>, song: SongId) -> Result<i64> {
        let known = self.state().catalogue.songs.get(&song).copied();
        if let Some(flags) = known.and_then(|song| song.flags) {
            return Ok(flags);
        }
        let privileges = self.privileges([song.0]).await?.items;
        let flags = privileges
            .iter()
            .find(|privilege| privilege.id == song.0)
            .map_or(0, |privilege| privilege.flag);
        let mut state = self.state();
        state.catalogue.note(&privileges);
        // Also stored if the answer does not contain the song, so that it is
        // only requested once.
        state.catalogue.songs.entry(song).or_default().flags = Some(flags);
        Ok(flags)
    }
}

impl MediaRecord {
    pub fn code(&self) -> i64 {
        self.code.0.unwrap_or(refusal::OK)
    }

    /// For an answer whose [`code`](Self::code) means success. `asked` is used
    /// if the service does not return a known quality.
    pub fn into_media(self, track: Track, asked: Quality, label: &str) -> Result<Media> {
        let (Some(url), Some(md5)) = (
            self.url.filter(|url| !url.is_empty()),
            self.md5.filter(|md5| !md5.is_empty()),
        ) else {
            let detail = format!("{label}: no URL for the song");
            return Err(Error::new(ErrorKind::Denied, detail));
        };

        let seconds = |value: f64| Duration::try_from_secs_f64(value).ok();
        let trial = match self.free_trial_info {
            Some(excerpt) => match (seconds(excerpt.start), seconds(excerpt.end)) {
                (Some(start), Some(end)) if start < end => Some(Trial { start, end }),
                _ => {
                    let detail = format!("{label}: invalid range of a preview clip");
                    return Err(Error::new(ErrorKind::Protocol, detail));
                }
            },
            None => None,
        };
        // For a preview clip, it is not known whether this is its length or the
        // song's.
        let duration = Some(self.time).filter(|&time| time > 0 && trial.is_none());
        Ok(Media {
            track,
            url: encrypted(url).into(),
            quality: match self.level.as_deref() {
                Some(level) => quality_named(level).unwrap_or(asked),
                // Happens with episodes.
                None => Quality::of_rate(self.br).unwrap_or(asked),
            },
            container: self.container.as_deref().map(container),
            size: self.size,
            bitrate: self.br,
            // Zero means that nothing was measured.
            gain: self.gain.filter(|gain| gain.abs() >= 0.0001),
            peak: self.peak.filter(|peak| *peak > 0.0),
            md5: Some(md5.to_ascii_lowercase().into()),
            valid_for: match self.expi {
                0 => VALID_FOR,
                seconds => Duration::from_secs(seconds),
            },
            duration: duration.map(Duration::from_millis),
            trial,
        })
    }
}
