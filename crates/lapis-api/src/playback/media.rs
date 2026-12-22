//! Where the sound of a track is.

use std::{sync::Arc, time::Duration};

use lapis_model::{
    Container, Error, ErrorKind, Media, MediaRequest, Quality, Result, Scene, SongId, Track, Trial,
};
use serde::Deserialize;

use super::{Terms, scene_number};
use crate::{
    client::Client,
    params::Params,
    records::{
        access::{Privilege, is_special, quality_name, quality_named, quality_to_ask},
        json::{Code, List, lax, loose},
    },
    refusal,
    transport::Request,
};

/// For something that has to be bought first.
const NOT_BOUGHT: i64 = -110;

/// How long addresses work, for an answer that does not say.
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

/// Seconds in the whole song.
#[derive(Deserialize)]
struct Excerpt {
    start: f64,
    end: f64,
}

#[derive(Deserialize)]
struct PrivilegesReply {
    #[serde(default)]
    data: List<Privilege>,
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
        };
        // The other places exist only for an account.
        let scene = match self.state().account() {
            Some(_) => scene,
            None => Scene::Elsewhere,
        };
        let (asked, immersion) = self.wanted(song, quality).await?;
        let request = Request::new(
            "/api/song/enhance/player/url/v1",
            Params::default()
                .with("ids", vec![format!(r#""{song}""#)])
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
        self.playback.notes().terms.insert(song, terms);
        let code = record.code();
        if code != refusal::OK {
            let message = record.message.as_deref();
            let mut error = refusal::of_question(request.label(), code, message);
            // For a song "not found" means that this account gets no address:
            // the service answers it for songs that are plainly there.
            if error.kind == ErrorKind::NotFound || code == NOT_BOUGHT {
                error.kind = ErrorKind::Denied;
            }
            return Err(error);
        }
        record.into_media(track, asked, request.label())
    }

    /// The quality to ask for, and the form surround sound should have.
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
        // Surround sound comes in one form for two channels and in others for
        // more; two is what every device can play.
        let immersion = if quality == Quality::Sky {
            "ste"
        } else {
            "c51"
        };
        Ok((quality_to_ask(quality, flags), immersion))
    }

    /// Which special qualities a song has.
    async fn flags(self: &Arc<Self>, song: SongId) -> Result<i64> {
        let epoch = {
            let state = self.state();
            if let Some(&flags) = state.flags.get(&song) {
                return Ok(flags);
            }
            state.epoch
        };
        let request = Request::new(
            "/api/song/enhance/privilege",
            Params::default().with("ids", format!(r#"["{song}"]"#)),
        );
        let reply: PrivilegesReply = self.ask(&request).await?;
        let flags = reply
            .data
            .items
            .iter()
            .find(|privilege| privilege.id == song.0)
            .map_or(0, |privilege| privilege.flag);
        let mut state = self.state();
        if state.epoch == epoch {
            state.flags.insert(song, flags);
        }
        Ok(flags)
    }
}

impl MediaRecord {
    pub fn code(&self) -> i64 {
        self.code.0.unwrap_or(refusal::OK)
    }

    /// For an answer whose [`code`](Self::code) is that of success. `asked`
    /// stands in for a quality the service gives no known name.
    pub fn into_media(self, track: Track, asked: Quality, label: &str) -> Result<Media> {
        let (Some(url), Some(md5)) = (
            self.url.filter(|url| !url.is_empty()),
            self.md5.filter(|md5| !md5.is_empty()),
        ) else {
            let detail = format!("{label}: no address for the song");
            return Err(Error::new(ErrorKind::Denied, detail));
        };
        // The hosts serve both; only one of them cannot be tampered with.
        let url = match url.strip_prefix("http://") {
            Some(rest) => format!("https://{rest}"),
            None => url,
        };
        let seconds = |value: f64| Duration::try_from_secs_f64(value).ok();
        let trial = match self.free_trial_info {
            Some(excerpt) => match (seconds(excerpt.start), seconds(excerpt.end)) {
                (Some(start), Some(end)) if start < end => Some(Trial { start, end }),
                _ => {
                    let detail = format!("{label}: an excerpt from nowhere");
                    return Err(Error::new(ErrorKind::Protocol, detail));
                }
            },
            None => None,
        };
        // Of an excerpt nobody knows whether this is its length or the song's.
        let duration = Some(self.time).filter(|&time| time > 0 && trial.is_none());
        Ok(Media {
            track,
            url: url.into(),
            quality: match self.level.as_deref() {
                Some(level) => quality_named(level).unwrap_or(asked),
                // Seen with episodes.
                None => quality_of_rate(self.br).unwrap_or(asked),
            },
            container: self
                .container
                .map(|name| match name.to_ascii_lowercase().as_str() {
                    "mp3" => Container::Mp3,
                    "m4a" => Container::M4a,
                    "flac" => Container::Flac,
                    _ => Container::Other,
                }),
            size: self.size,
            bitrate: self.br,
            // Nothing measured is written as zero.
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

/// Where the service's own client draws the lines.
fn quality_of_rate(rate: u32) -> Option<Quality> {
    Some(match rate {
        0 => return None,
        1..=150_000 => Quality::Standard,
        150_001..=300_000 => Quality::Higher,
        300_001..=400_000 => Quality::ExHigh,
        400_001..1_999_000 => Quality::Lossless,
        _ => Quality::HiRes,
    })
}
