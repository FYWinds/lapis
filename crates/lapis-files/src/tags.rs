//! Reads the tags and properties of audio files.

use std::{
    borrow::Cow,
    io::{self, BufReader, Cursor, Read, Seek},
    panic::{self, AssertUnwindSafe},
    path::Path,
    sync::Arc,
    time::Duration,
};

use lapis_model::Quality;
use lofty::{
    TextEncoding,
    aac::AacFile,
    config::{ParseOptions, ParsingMode},
    file::{AudioFile as _, FileType, TaggedFileExt},
    id3::v2::{Frame, FrameId, Id3v2Tag, TextInformationFrame},
    mp4::{Mp4Codec, Mp4File},
    mpeg::MpegFile,
    picture::PictureType,
    probe::Probe,
    properties::FileProperties,
    tag::{Accessor, ItemKey, Tag},
};
use serde::{Deserialize, Serialize};

use crate::{ncm::AudioFile, note::Note, text};

/// Extensions of audio files, whether or not they can be played.
const EXTENSIONS: [&str; 13] = [
    "mp3", "flac", "m4a", "aac", "wav", "ogg", "opus", "ape", "wma", "amr", "mid", "midi", "ncm",
];

pub(crate) fn is_music(extension: &str) -> bool {
    let mut all = EXTENSIONS.iter();
    all.any(|other| extension.eq_ignore_ascii_case(other))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Mp3,
    M4a,
    Flac,
    Wav,
    Aac,
    Ogg,
    Opus,
    Ape,
    Wma,
    Amr,
    Midi,
    Other,
}

impl Format {
    fn of_type(kind: FileType) -> Self {
        match kind {
            FileType::Mpeg => Self::Mp3,
            FileType::Mp4 => Self::M4a,
            FileType::Flac => Self::Flac,
            FileType::Wav => Self::Wav,
            FileType::Aac => Self::Aac,
            FileType::Vorbis => Self::Ogg,
            FileType::Opus => Self::Opus,
            FileType::Ape => Self::Ape,
            _ => Self::Other,
        }
    }

    pub(crate) fn of_extension(path: &Path) -> Self {
        let extension = path.extension().unwrap_or_default().to_string_lossy();
        match &*extension.to_ascii_lowercase() {
            "mp3" => Self::Mp3,
            "m4a" | "mp4" => Self::M4a,
            "flac" => Self::Flac,
            "wav" => Self::Wav,
            "aac" => Self::Aac,
            "ogg" => Self::Ogg,
            "opus" => Self::Opus,
            "ape" => Self::Ape,
            "wma" => Self::Wma,
            "amr" => Self::Amr,
            "mid" | "midi" => Self::Midi,
            _ => Self::Other,
        }
    }

    /// The usual extension for this format.
    pub fn extension(self) -> Option<&'static str> {
        Some(match self {
            Self::Mp3 => "mp3",
            Self::M4a => "m4a",
            Self::Flac => "flac",
            Self::Wav => "wav",
            Self::Aac => "aac",
            Self::Ogg => "ogg",
            Self::Opus => "opus",
            Self::Ape => "ape",
            Self::Wma => "wma",
            Self::Amr => "amr",
            Self::Midi => "mid",
            Self::Other => return None,
        })
    }

    /// Whether the built-in decoder supports this format.
    pub fn plays(self) -> bool {
        matches!(
            self,
            Self::Mp3 | Self::M4a | Self::Flac | Self::Wav | Self::Aac | Self::Ogg
        )
    }
}

/// Tags and properties of an audio file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileInfo {
    /// Detected from the content. For an `.ncm` file, the format of the audio inside.
    pub format: Format,
    /// Whether the audio is inside an `.ncm` file.
    pub sealed: bool,
    pub tags: Tags,
    pub duration: Option<Duration>,
    /// Bits per second. Zero if unknown.
    pub bitrate: u32,
    /// Samples per second, and bits per sample for lossless audio. Zero if
    /// unknown.
    #[serde(default)]
    pub sample_rate: u32,
    #[serde(default)]
    pub bit_depth: u8,
    /// Loudness correction in dB, and the peak sample value, where 1 is full scale.
    #[serde(default)]
    pub gain: Option<f32>,
    #[serde(default)]
    pub peak: Option<f32>,
    /// See [`Note::parse`].
    pub note: Option<Arc<str>>,
    pub problem: Option<Problem>,
}

/// Missing strings are empty, and missing numbers are zero.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tags {
    pub title: Arc<str>,
    pub artists: Arc<[Arc<str>]>,
    pub album: Arc<str>,
    pub album_artist: Arc<str>,
    pub disc: u32,
    pub number: u32,
}

impl Tags {
    /// Fills in missing fields from `other`.
    fn fill(&mut self, other: Self) {
        let text = |to: &mut Arc<str>, from: Arc<str>| {
            if to.is_empty() {
                *to = from;
            }
        };
        text(&mut self.title, other.title);
        text(&mut self.album, other.album);
        text(&mut self.album_artist, other.album_artist);
        if self.artists.is_empty() {
            self.artists = other.artists;
        }
        if self.number == 0 {
            self.number = other.number;
        }
        if self.disc == 0 {
            self.disc = other.disc;
        }
    }
}

/// Trims the strings and drops the empty ones.
fn clean(texts: Vec<String>) -> impl Iterator<Item = Arc<str>> {
    let texts = texts.into_iter().map(|text| {
        let text = text.trim_matches(|c: char| c.is_whitespace() || c.is_control());
        Arc::<str>::from(text)
    });
    texts.filter(|text| !text.is_empty())
}

fn first(texts: Vec<String>) -> Arc<str> {
    clean(texts).next().unwrap_or_default()
}

/// Why a file cannot be played.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Problem {
    /// There is no decoder for this kind of file.
    Unsupported,
    /// The content is damaged or does not match the format.
    Damaged,
}

impl FileInfo {
    /// For a file that cannot be parsed.
    pub(crate) fn damaged(path: &Path) -> Self {
        Self {
            format: Format::of_extension(path),
            sealed: false,
            tags: Tags::default(),
            duration: None,
            bitrate: 0,
            sample_rate: 0,
            bit_depth: 0,
            gain: None,
            peak: None,
            note: None,
            problem: Some(Problem::Damaged),
        }
    }

    /// Returns the matching quality level of the service, based on the audio
    /// itself. The note is only used to tell apart levels that look the same.
    pub fn quality(&self) -> Quality {
        /// The highest sample rate and bit depth below Hi-Res.
        const PLAIN: (u32, u8) = (48_000, 16);
        let by_rate = Quality::of_rate(self.bitrate);
        let is_lossless =
            self.bit_depth > 0 || matches!(self.format, Format::Flac | Format::Wav | Format::Ape);
        if !is_lossless {
            return by_rate.unwrap_or(Quality::Standard);
        }
        let quality = if self.sample_rate == 0 {
            by_rate.unwrap_or(Quality::Lossless).max(Quality::Lossless)
        } else if self.sample_rate > PLAIN.0 || self.bit_depth > PLAIN.1 {
            Quality::HiRes
        } else {
            Quality::Lossless
        };
        if quality < Quality::HiRes {
            return quality;
        }
        let note = self.note.as_deref().and_then(Note::parse);
        match note.and_then(|note| note.song()?.quality) {
            // The service also has files with a higher bit depth at this level.
            Some(Quality::Lossless) if self.sample_rate <= PLAIN.0 => Quality::Lossless,
            Some(noted) => noted.max(quality),
            None => quality,
        }
    }
}

/// Reads the tags and properties of a file. Fails only if the file cannot be read
/// at all. Invalid content is reported as a [`Problem`].
///
/// Reads from disk and blocks the caller.
pub fn read(path: &Path) -> io::Result<FileInfo> {
    guarded(|| try_read(path)).unwrap_or_else(|| Ok(FileInfo::damaged(path)))
}

/// Runs a third-party parser and returns `None` if it panics. Files can contain
/// anything, and a single file must not stop the processing of all others.
pub(crate) fn guarded<T>(work: impl FnOnce() -> T) -> Option<T> {
    let result = panic::catch_unwind(AssertUnwindSafe(work));
    if result.is_err() {
        log::error!("a parser panicked");
    }
    result.ok()
}

fn try_read(path: &Path) -> io::Result<FileInfo> {
    let damaged = |format| FileInfo {
        format,
        ..FileInfo::damaged(path)
    };
    let claimed = Format::of_extension(path);
    let file = match AudioFile::open(path) {
        Ok(file) => Arc::new(file),
        Err(error) if error.kind() == io::ErrorKind::InvalidData => return Ok(damaged(claimed)),
        Err(error) => return Err(error),
    };
    let kind = probe(&file, claimed)?;
    let format = match kind {
        Some(kind) => Format::of_type(kind),
        None => claimed,
    };
    // Other programs may have written invalid tags. The audio can still be fine.
    let found = kind.and_then(|kind| {
        let read = |tags| parse(&mut BufReader::new(file.reader()), kind, tags).ok();
        read(true).or_else(|| read(false))
    });
    let misplaced = file.misplaced_tag()?;
    let mut info = match found {
        Some(found) => {
            let properties = &found.properties;
            let mut duration = Some(properties.duration()).filter(|length| !length.is_zero());
            let mut kbps = properties.audio_bitrate().filter(|kbps| *kbps > 0);
            let mut sample_rate = properties.sample_rate().unwrap_or(0);
            let mut plays = format.plays() && found.plays;
            // Some variants of AAC are not supported, and not every file declares
            // its variant.
            if matches!(format, Format::Aac | Format::M4a) {
                match lapis_audio::probe(file.clone()) {
                    Ok(sound) => {
                        // For HE-AAC, the headers may only describe the core layer
                        // that older decoders use.
                        sample_rate = sound.sample_rate;
                        // The file does not contain these values, and the parser
                        // only estimates them from its beginning.
                        if format == Format::Aac {
                            (duration, kbps) = (sound.duration, None);
                        }
                    }
                    Err(lapis_audio::Error::Unsupported(_)) => plays = false,
                    _ => {}
                }
            }
            let bitrate = kbps.map_or_else(
                || average_bitrate(file.size(), duration),
                |kbps| kbps.saturating_mul(1000),
            );
            let problem = match (plays, duration) {
                (false, _) => Some(Problem::Unsupported),
                // Fragmented files do not contain their duration.
                (true, None) if format == Format::M4a => None,
                (true, None) => Some(Problem::Damaged),
                (true, Some(_)) => None,
            };
            FileInfo {
                tags: found.tags,
                duration,
                bitrate,
                sample_rate,
                bit_depth: properties.bit_depth().unwrap_or(0),
                gain: found.gain,
                peak: found.peak,
                note: found.note.map(Into::into),
                problem,
                ..damaged(format)
            }
        }
        // There is no decoder for these files, whether or not they are damaged.
        None if !claimed.plays() => FileInfo {
            problem: Some(Problem::Unsupported),
            ..damaged(claimed)
        },
        None => damaged(format),
    };
    if let Some(tag) = misplaced.and_then(|tag| parse_tag(tag, false)) {
        let mut more = Collected::default();
        more.add_id3v2(&tag);
        info.tags.fill(more.tags);
        info.note = info.note.or(more.note.map(Into::into));
        info.gain = info.gain.or(more.gain);
        info.peak = info.peak.or(more.peak);
    }
    if let Some(ncm) = file.ncm() {
        info.sealed = true;
        info.note = ncm.note().map(Into::into).or(info.note);
    }
    complete(&mut info);
    Ok(info)
}

fn average_bitrate(size: u64, duration: Option<Duration>) -> u32 {
    duration.map_or(0, |length| {
        (size as f64 * 8.0 / length.as_secs_f64()).min(f64::from(u32::MAX)) as u32
    })
}

/// Fills in missing tags from the note of the service. The note also lists the
/// artists separately, while the tags have them in one string.
fn complete(info: &mut FileInfo) {
    let note = info.note.as_deref().and_then(Note::parse);
    let Some(noted) = note.and_then(|note| note.song()) else {
        return;
    };
    let tags = &mut info.tags;
    let names: Arc<[Arc<str>]> = noted.artists.iter().map(|a| a.name.clone()).collect();
    if matches!(&*tags.artists, [one] if **one == *joined(&names)) {
        tags.artists = Arc::default();
    }
    tags.fill(Tags {
        title: noted.title,
        artists: names,
        album: noted.album.name,
        ..Tags::default()
    });
    info.gain = info.gain.or(noted.gain);
    info.duration = info
        .duration
        .or(Some(noted.duration).filter(|length| !length.is_zero()));
}

/// Joins several names into one string, like the official client.
pub(crate) fn joined(names: &[Arc<str>]) -> String {
    names.join("/")
}

/// Detects the file type. There may be more data before the audio than the
/// detection searches. In that case, the extension decides.
fn probe(file: &AudioFile, claimed: Format) -> io::Result<Option<FileType>> {
    let probe = Probe::new(BufReader::new(file.reader())).guess_file_type()?;
    Ok(probe.file_type().or(match claimed {
        Format::Mp3 => Some(FileType::Mpeg),
        Format::Aac => Some(FileType::Aac),
        _ => None,
    }))
}

struct Found {
    tags: Tags,
    note: Option<String>,
    gain: Option<f32>,
    peak: Option<f32>,
    properties: FileProperties,
    plays: bool,
}

fn options(tags: bool, pictures: bool) -> ParseOptions {
    ParseOptions::new()
        .parsing_mode(ParsingMode::Relaxed)
        .read_tags(tags)
        .read_cover_art(pictures)
        .to_owned()
}

fn parse(
    from: &mut (impl Read + Seek),
    kind: FileType,
    tags: bool,
) -> Result<Found, Box<dyn std::error::Error>> {
    from.rewind()?;
    let options = options(tags, false);
    let mut found = Collected::default();
    let mut plays = true;
    let properties = match kind {
        // Only ID3 tags can contain text in an encoding that they do not declare.
        FileType::Mpeg => {
            let file = MpegFile::read_from(from, options)?;
            file.id3v2().iter().for_each(|tag| found.add_id3v2(tag));
            let ape = file.ape().cloned().map(Tag::from);
            ape.iter().for_each(|tag| found.add(tag, false));
            let old = file.id3v1().cloned().map(Tag::from);
            old.iter().for_each(|tag| found.add(tag, true));
            FileProperties::from(*file.properties())
        }
        FileType::Aac => {
            let file = AacFile::read_from(from, options)?;
            file.id3v2().iter().for_each(|tag| found.add_id3v2(tag));
            let old = file.id3v1().cloned().map(Tag::from);
            old.iter().for_each(|tag| found.add(tag, true));
            FileProperties::from(*file.properties())
        }
        FileType::Mp4 => {
            let file = Mp4File::read_from(from, options)?;
            let tag = file.ilst().cloned().map(Tag::from);
            tag.iter().for_each(|tag| found.add(tag, false));
            let properties = file.properties().clone();
            plays = matches!(
                properties.codec(),
                Some(Mp4Codec::AAC | Mp4Codec::MP3 | Mp4Codec::FLAC | Mp4Codec::ALAC)
            );
            FileProperties::from(properties)
        }
        _ => {
            let file = Probe::with_file_type(from, kind).options(options).read()?;
            file.tags().iter().for_each(|tag| found.add(tag, false));
            file.properties().clone()
        }
    };
    Ok(Found {
        tags: found.tags,
        note: found.note,
        gain: found.gain,
        peak: found.peak,
        properties,
        plays,
    })
}

/// Parses an ID3 tag that was wrongly written before a file of another format.
fn parse_tag(mut tag: Vec<u8>, pictures: bool) -> Option<Id3v2Tag> {
    // The parser also searches the end for tags, so there must be enough data.
    tag.resize(tag.len() + 1024, 0);
    let options = options(true, pictures).read_properties(false).to_owned();
    let mut file = MpegFile::read_from(&mut Cursor::new(tag), options).ok()?;
    file.remove_id3v2()
}

/// Combines the tags of a file. Each field comes from the first tag that has it.
#[derive(Default)]
struct Collected {
    tags: Tags,
    note: Option<String>,
    gain: Option<f32>,
    peak: Option<f32>,
}

impl Collected {
    fn add(&mut self, tag: &Tag, old: bool) {
        let mend = |value: &str| if old { text::mend(value) } else { value.into() };
        let texts = |key| tag.get_strings(key).map(mend).collect::<Vec<_>>();
        self.tags.fill(Tags {
            title: first(texts(ItemKey::TrackTitle)),
            artists: clean(texts(ItemKey::TrackArtist)).collect(),
            album: first(texts(ItemKey::AlbumTitle)),
            album_artist: first(texts(ItemKey::AlbumArtist)),
            number: tag.track().unwrap_or(0),
            disc: tag.disk().unwrap_or(0),
        });
        let note = tag.items().filter_map(|item| item.value().text());
        self.take_note(note);
        self.take_loudness(
            tag.get_string(ItemKey::ReplayGainTrackGain),
            tag.get_string(ItemKey::ReplayGainTrackPeak),
        );
    }

    fn add_id3v2(&mut self, tag: &Id3v2Tag) {
        let texts = |id| {
            let frame = tag.get(&FrameId::Valid(Cow::Borrowed(id)));
            let Some(Frame::Text(TextInformationFrame {
                value, encoding, ..
            })) = frame
            else {
                return Vec::new();
            };
            let parts = value.split('\0');
            if *encoding == TextEncoding::Latin1 {
                parts.map(text::mend).collect()
            } else {
                parts.map(Into::into).collect()
            }
        };
        self.tags.fill(Tags {
            title: first(texts("TIT2")),
            artists: clean(texts("TPE1")).collect(),
            album: first(texts("TALB")),
            album_artist: first(texts("TPE2")),
            number: tag.track().unwrap_or(0),
            disc: tag.disk().unwrap_or(0),
        });
        self.take_note(tag.into_iter().filter_map(|frame| match frame {
            Frame::Comment(comment) => Some(&*comment.content),
            Frame::UserText(text) => Some(&*text.content),
            _ => None,
        }));
        let user_text = |name: &str| {
            let mut texts = tag.into_iter().filter_map(|frame| match frame {
                Frame::UserText(text) => Some(text),
                _ => None,
            });
            let found = texts.find(|text| text.description.eq_ignore_ascii_case(name));
            found.map(|text| &*text.content)
        };
        self.take_loudness(
            user_text("REPLAYGAIN_TRACK_GAIN"),
            user_text("REPLAYGAIN_TRACK_PEAK"),
        );
    }

    /// The gain is relative to -18 LUFS, the same reference as in the service.
    fn take_loudness(&mut self, gain: Option<&str>, peak: Option<&str>) {
        let number = |text: Option<&str>| {
            let text = text?.trim().trim_end_matches(['d', 'D', 'b', 'B', ' ']);
            text.parse::<f32>().ok().filter(|number| number.is_finite())
        };
        self.gain = self.gain.or(number(gain).filter(|gain| gain.abs() < 60.0));
        self.peak = self.peak.or(number(peak).filter(|peak| *peak > 0.0));
    }

    fn take_note<'a>(&mut self, mut texts: impl Iterator<Item = &'a str>) {
        if self.note.is_none() {
            self.note = texts.find(|text| Note::is_note(text)).map(Into::into);
        }
    }
}

/// Returns the embedded picture. Reads from disk and blocks the caller.
pub fn cover(path: &Path) -> io::Result<Option<Vec<u8>>> {
    guarded(|| try_cover(path)).unwrap_or(Ok(None))
}

fn try_cover(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let file = AudioFile::open(path)?;
    if let Some(cover) = file.ncm().map(|ncm| ncm.cover()).transpose()?.flatten() {
        return Ok(Some(cover));
    }
    let Some(kind) = probe(&file, Format::of_extension(path))? else {
        return Ok(None);
    };
    if let Some(tag) = file.misplaced_tag()?.and_then(|tag| parse_tag(tag, true)) {
        let mut pictures = tag.into_iter().filter_map(|frame| match frame {
            Frame::Picture(frame) => Some(frame.picture.data().to_vec()),
            _ => None,
        });
        if let Some(picture) = pictures.next() {
            return Ok(Some(picture));
        }
    }
    let options = options(true, true).read_properties(false).to_owned();
    let from = BufReader::new(file.reader());
    let read = Probe::with_file_type(from, kind).options(options).read();
    let Ok(read) = read else {
        return Ok(None);
    };
    // Prefer the front cover, but accept any other picture.
    let pictures = || read.tags().iter().flat_map(Tag::pictures);
    let front = pictures().find(|picture| picture.pic_type() == PictureType::CoverFront);
    let best = front.or_else(|| pictures().next());
    Ok(best
        .map(|picture| picture.data().to_vec())
        .filter(|data| !data.is_empty()))
}

/// Returns the embedded lyrics. Reads from disk and blocks the caller.
pub(crate) fn lyrics(path: &Path) -> io::Result<Option<String>> {
    guarded(|| try_lyrics(path)).unwrap_or(Ok(None))
}

fn try_lyrics(path: &Path) -> io::Result<Option<String>> {
    let file = AudioFile::open(path)?;
    let Some(kind) = probe(&file, Format::of_extension(path))? else {
        return Ok(None);
    };
    let options = options(true, false).read_properties(false).to_owned();
    let from = BufReader::new(file.reader());
    let Ok(read) = Probe::with_file_type(from, kind).options(options).read() else {
        return Ok(None);
    };
    let keys = [ItemKey::Lyrics, ItemKey::UnsyncLyrics];
    let mut texts = (read.tags().iter()).flat_map(|tag| keys.map(|key| tag.get_string(key)));
    Ok(texts.find_map(|text| text.map(Into::into)))
}

#[cfg(test)]
mod tests;
