//! The note that the official client writes into a file to recognize its song
//! later. It is a line of text in the comment tag, or before the audio in an
//! `.ncm` file.
//!
//! Anyone can write such a note, so it is only a hint.

use std::{
    sync::{Arc, LazyLock},
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use lapis_model::{
    AlbumId, AlbumRef, ArtistId, ArtistRef, Artwork, Episode, EpisodeId, EpisodeLabel, Label,
    PodcastId, PodcastRef, Quality, Song, SongId, UserId, UserRef,
};
use serde::{Serialize, Serializer};
use serde_json::{Number, Value};

use crate::ncm::{fixed_key, open_blocks, seal_blocks};

const MARK: &str = "163 key(Don't modify):";
static KEY: LazyLock<[u8; 16]> = LazyLock::new(|| fixed_key("IzE0bGprXyFcXSYwVTwnKA=="));

/// The decrypted content of a note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub kind: NoteKind,
    /// The original JSON text.
    pub json: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteKind {
    Song,
    Episode,
    /// A video, or a kind that was added later.
    Other(String),
}

impl Note {
    pub fn is_note(text: &str) -> bool {
        text.starts_with(MARK)
    }

    /// Returns `None` for any other text, and for a truncated or modified note.
    pub fn parse(text: &str) -> Option<Self> {
        let sealed = text.strip_prefix(MARK)?.trim_end_matches(['\0', ' ']);
        let plain = open_blocks(&KEY, STANDARD.decode(sealed).ok()?)?;
        let plain = String::from_utf8(plain).ok()?;
        let (kind, json) = plain.split_once(':')?;
        Some(Self {
            kind: match kind {
                "music" => NoteKind::Song,
                "dj" => NoteKind::Episode,
                other => NoteKind::Other(other.into()),
            },
            json: json.trim_matches(char::is_control).into(),
        })
    }

    /// Returns the encrypted line to write into the file.
    pub fn text(&self) -> String {
        let kind = match &self.kind {
            NoteKind::Song => "music",
            NoteKind::Episode => "dj",
            NoteKind::Other(other) => other,
        };
        let plain = format!("{kind}:{}", self.json);
        let sealed = seal_blocks(&KEY, plain.into_bytes());
        let mut text = String::with_capacity(MARK.len() + sealed.len().div_ceil(3) * 4);
        text.push_str(MARK);
        STANDARD.encode_string(sealed, &mut text);
        text
    }

    /// Creates the note for a song. `sealed` means that it goes into an `.ncm` file.
    pub fn of_song(song: &Song, label: &Label, file: &FileFacts, sealed: bool) -> Self {
        let json = to_json(&SongNote {
            music_id: song.id.to_string(),
            music_name: song.title.trim(),
            artist: song.artists.iter().map(name_and_id).collect(),
            album_id: song.album.id.map_or(0, |id| id.0).to_string(),
            album: &song.album.name,
            album_pic_doc_id: label.artwork.to_string(),
            album_pic: address(&song.album.artwork),
            bitrate: file.bitrate,
            mp3_doc_id: file.md5,
            duration: song.duration.as_millis() as u64,
            mv_id: match label.video {
                0 => String::new(),
                video => video.to_string(),
            },
            alias: &label.aliases,
            trans_names: &label.translations,
            format: file.format,
            fee: label.fee,
            volume_delta: file.gain,
            privilege: sealed.then_some(Rights { flag: label.flag }),
        });
        Self {
            kind: NoteKind::Song,
            json,
        }
    }

    /// Creates the note for an episode.
    pub fn of_episode(
        episode: &Episode,
        label: &Label,
        more: &EpisodeLabel,
        file: &FileFacts,
    ) -> Self {
        let host = episode.host.as_ref();
        let json = to_json(&EpisodeNote {
            program_id: episode.id.to_string(),
            dj_id: host.map_or(0, |host| host.id.0).to_string(),
            dj_name: host.map_or("", |host| &host.name),
            program_name: &episode.title,
            brand: &more.brand,
            serial: more.serial,
            main_music: MainMusic {
                music_id: more.sound.to_string(),
                music_name: &episode.title,
                album_pic_doc_id: label.artwork.to_string(),
                album_pic: address(&episode.artwork),
                bitrate: file.bitrate,
                mp3_doc_id: file.md5,
                duration: episode.duration.as_millis() as u64,
                format: file.format,
            },
            dj_avatar_url: host.map_or("", |host| address(&host.avatar)),
            create_time: episode.published_at.unwrap_or_default(),
            program_desc: episode.description.as_deref().unwrap_or(""),
            radio_id: episode.podcast.id.to_string(),
            radio_name: &episode.podcast.title,
            radio_desc: &more.podcast_description,
            radio_category_id: more.category,
            radio_category: &more.category_name,
            radio_fee_type: more.podcast_fee,
            radio_fee_scope: more.podcast_fee_scope,
            volume_delta: file.gain,
        });
        Self {
            kind: NoteKind::Episode,
            json,
        }
    }

    /// Returns the song that the note describes. Older files have different fields,
    /// and numbers can be strings.
    pub fn song(&self) -> Option<NotedSong> {
        if self.kind != NoteKind::Song {
            return None;
        }
        let json: Value = serde_json::from_str(&self.json).ok()?;
        let artists = json["artist"].as_array().map(Vec::as_slice);
        let artists = artists.unwrap_or_default().iter().filter_map(|artist| {
            Some(ArtistRef {
                name: artist.get(0)?.as_str()?.into(),
                id: artist.get(1).and_then(number).and_then(ArtistId::nonzero),
            })
        });
        let text = |key: &str| json[key].as_str().unwrap_or("");
        Some(NotedSong {
            id: SongId(number(&json["musicId"]).filter(|id| *id > 0)?),
            title: text("musicName").into(),
            artists: artists.collect(),
            album: AlbumRef {
                id: number(&json["albumId"]).and_then(AlbumId::nonzero),
                name: text("album").into(),
                artwork: match text("albumPic") {
                    "" => Artwork::None,
                    address => Artwork::Remote(address.into()),
                },
            },
            duration: Duration::from_millis(number(&json["duration"]).unwrap_or(0)),
            quality: number(&json["bitrate"]).and_then(nominal_quality),
            md5: json["mp3DocId"].as_str().map(Into::into),
            // Zero means that the gain is unknown.
            gain: json["volumeDelta"]
                .as_f64()
                .filter(|gain| *gain != 0.0)
                .map(|gain| gain as f32),
        })
    }

    /// Returns the episode that the note describes.
    pub fn episode(&self) -> Option<Episode> {
        if self.kind != NoteKind::Episode {
            return None;
        }
        let json: Value = serde_json::from_str(&self.json).ok()?;
        let text = |key: &str| json[key].as_str().unwrap_or("");
        let picture = |value: &Value| match value.as_str() {
            None | Some("") => Artwork::None,
            Some(address) => Artwork::Remote(address.into()),
        };
        let sound = &json["mainMusic"];
        let host = number(&json["djId"]).filter(|id| *id > 0);
        let positive = |key: &str| number(&json[key]).filter(|number| *number > 0);
        Some(Episode {
            id: EpisodeId(positive("programId")?),
            title: text("programName").into(),
            artwork: picture(&sound["albumPic"]),
            podcast: PodcastRef {
                id: PodcastId(positive("radioId").unwrap_or(0)),
                title: text("radioName").into(),
                artwork: Artwork::None,
            },
            host: host.map(|id| UserRef {
                id: UserId(id),
                name: text("djName").into(),
                avatar: picture(&json["djAvatarUrl"]),
            }),
            play_count: 0,
            mark: None,
            number: positive("serial").and_then(|serial| serial.try_into().ok()),
            published_at: positive("createTime").and_then(|time| time.try_into().ok()),
            duration: Duration::from_millis(number(&sound["duration"]).unwrap_or(0)),
            description: json["programDesc"].as_str().map(Into::into),
            songs: Vec::new(),
        })
    }
}

/// The song described by a note. Missing values are empty or zero.
#[derive(Debug, Clone, PartialEq)]
pub struct NotedSong {
    pub id: SongId,
    pub title: Arc<str>,
    pub artists: Arc<[ArtistRef]>,
    pub album: AlbumRef,
    pub duration: Duration,
    /// The quality level of the service, if it was saved.
    pub quality: Option<Quality>,
    /// The checksum of the original file, before any tags were written.
    pub md5: Option<Arc<str>>,
    /// Loudness correction in dB.
    pub gain: Option<f32>,
}

/// Information about the file itself that is part of a note.
#[derive(Debug, Clone, Copy)]
pub struct FileFacts<'a> {
    /// Bits per second; see [`nominal_bitrate`].
    pub bitrate: u32,
    /// The checksum before any tags were written.
    pub md5: &'a str,
    /// The file extension.
    pub format: &'a str,
    /// Loudness correction in dB.
    pub gain: Option<f32>,
}

/// The values that the service uses for the quality levels, in order. They are not
/// the actual bit rates.
const NOMINAL: [(Quality, u32); 10] = [
    (Quality::Standard, 128_000),
    (Quality::Higher, 192_000),
    (Quality::ExHigh, 320_000),
    (Quality::Lossless, 999_000),
    (Quality::HiRes, 1_999_000),
    (Quality::Dolby, 2_999_000),
    (Quality::JyEffect, 3_999_000),
    (Quality::JyMaster, 4_999_000),
    (Quality::Sky, 5_999_000),
    (Quality::Vivid, 6_999_000),
];

pub fn nominal_bitrate(quality: Quality) -> u32 {
    NOMINAL[quality as usize].1
}

fn nominal_quality(bitrate: u64) -> Option<Quality> {
    let mut all = NOMINAL.iter();
    let found = all.find(|(_, nominal)| u64::from(*nominal) == bitrate);
    found.map(|(quality, _)| *quality)
}

fn number(value: &Value) -> Option<u64> {
    match value {
        Value::Number(number) => number.as_u64(),
        Value::String(text) => text.parse().ok(),
        _ => None,
    }
}

fn name_and_id(artist: &ArtistRef) -> (&str, Value) {
    let id = match artist.id {
        None => Value::from(0),
        Some(id) => Value::from(id.to_string()),
    };
    (artist.name.trim(), id)
}

fn address(artwork: &Artwork) -> &str {
    match artwork {
        Artwork::Remote(address) => address,
        Artwork::None | Artwork::File(_) => "",
    }
}

fn to_json(note: &impl Serialize) -> String {
    serde_json::to_string(note).expect("the note only contains strings and numbers")
}

/// Writes a missing value as zero, and whole numbers without a fraction.
fn gain<S: Serializer>(gain: &Option<f32>, to: S) -> Result<S::Ok, S::Error> {
    let gain = gain.unwrap_or(0.0);
    if gain.fract() == 0.0 {
        return Number::from(gain as i64).serialize(to);
    }
    to.serialize_f32(gain)
}

// The fields are in the same order as in the official client.

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SongNote<'a> {
    music_id: String,
    music_name: &'a str,
    artist: Vec<(&'a str, Value)>,
    album_id: String,
    album: &'a str,
    album_pic_doc_id: String,
    album_pic: &'a str,
    bitrate: u32,
    mp3_doc_id: &'a str,
    duration: u64,
    mv_id: String,
    alias: &'a [Arc<str>],
    trans_names: &'a [Arc<str>],
    format: &'a str,
    fee: i32,
    #[serde(serialize_with = "gain")]
    volume_delta: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    privilege: Option<Rights>,
}

#[derive(Serialize)]
struct Rights {
    flag: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EpisodeNote<'a> {
    program_id: String,
    dj_id: String,
    dj_name: &'a str,
    program_name: &'a str,
    brand: &'a str,
    serial: i64,
    main_music: MainMusic<'a>,
    dj_avatar_url: &'a str,
    create_time: i64,
    program_desc: &'a str,
    radio_id: String,
    radio_name: &'a str,
    radio_desc: &'a str,
    radio_category_id: u64,
    radio_category: &'a str,
    radio_fee_type: i32,
    radio_fee_scope: i32,
    #[serde(serialize_with = "gain")]
    volume_delta: Option<f32>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MainMusic<'a> {
    music_id: String,
    music_name: &'a str,
    album_pic_doc_id: String,
    album_pic: &'a str,
    bitrate: u32,
    mp3_doc_id: &'a str,
    duration: u64,
    format: &'a str,
}

#[cfg(test)]
mod tests;
