//! Writes tags into downloaded files exactly like the official client, because
//! that client and other programs recognize the files by them.
//!
//! Existing tags are kept unless there is a new value for them. Tags that the
//! official client does not write come after the others and only fill gaps.

mod mp4;

use std::{
    borrow::Cow,
    collections::HashSet,
    fmt,
    fs::{self, File, OpenOptions},
    io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    ops::Range,
    path::Path,
};

use lofty::{
    config::{ParseOptions, WriteOptions},
    file::AudioFile,
    id3::v2::Id3v2Tag,
    mp4::{Atom, AtomData, AtomIdent, Mp4File},
    mpeg::MpegFile,
    picture::{MimeType, Picture, PictureType},
    tag::{Accessor, TagExt},
};

use crate::{
    extra::{Extra, ExtraTags, name_of, named},
    ncm::read_full,
    tags::{Format, guarded},
};

/// The tags to write into a file. Empty strings and zeros keep the old values.
#[derive(Debug, Clone, Copy, Default)]
pub struct NewTags<'a> {
    pub title: &'a str,
    /// All artists, joined into one string.
    pub artist: &'a str,
    pub album: &'a str,
    pub number: u32,
    /// Only written to MP3 files, in the format used by the service.
    pub disc: &'a str,
    /// See [`Note::text`](crate::Note::text).
    pub note: Option<&'a str>,
    pub cover: Option<&'a [u8]>,
    /// Left out if they cannot be written.
    pub extra: Option<&'a ExtraTags>,
}

type Error = Box<dyn std::error::Error + Send + Sync>;

#[derive(Debug)]
pub struct LabelError(Error);

impl LabelError {
    /// The underlying disk error, if there is one.
    pub fn io(&self) -> Option<&io::Error> {
        self.0.downcast_ref()
    }
}

impl fmt::Display for LabelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for LabelError {}

/// Writes a copy of a file with these tags. Returns false if the format does not
/// support tags. No copy is left in that case or after a failure.
///
/// Accesses the disk and blocks the caller.
pub fn label(from: &Path, to: &Path, tags: &NewTags) -> Result<bool, LabelError> {
    let mut result = parsed(|| try_label(from, to, tags));
    if let Err(error) = &result
        && tags.extra.is_some()
        && error.io().is_none()
    {
        log::warn!("the additional tags could not be written: {error}");
        let tags = NewTags {
            extra: None,
            ..*tags
        };
        result = parsed(|| try_label(from, to, &tags));
    }
    if result.is_err() {
        // The file is incomplete, if it exists at all.
        let _ = fs::remove_file(to);
    }
    result
}

fn parsed<T>(work: impl FnOnce() -> Result<T, Error>) -> Result<T, LabelError> {
    let result = guarded(work).unwrap_or_else(|| Err("the parser panicked".into()));
    result.map_err(LabelError)
}

/// The values to add to a file, by tag.
pub(crate) type Gaps = [(Extra, String)];

/// Returns the format whose tags a file has. The official client writes ID3 tags
/// into every file that is called `.mp3`, even if it contains M4A data.
fn tag_format(file: &File) -> io::Result<Option<Format>> {
    let format = sniff(file)?;
    let mut start = [0; 3];
    read_full(file, 0, &mut start)?;
    Ok(match format {
        Some(Format::M4a) if start == *b"ID3" => Some(Format::Mp3),
        format => format,
    })
}

/// Returns which of the additional tags a file has. `None` if its format does not
/// support tags.
pub(crate) fn extras_of(file: &File) -> Result<Option<HashSet<Extra>>, LabelError> {
    parsed(|| {
        Ok(Some(match tag_format(file)? {
            Some(Format::Mp3) => Id3Tag::read(file)?.extras(),
            Some(Format::Flac) => FlacHead::read(file)?.extras()?,
            Some(Format::M4a) => mp4::extras_of(file)?,
            _ => return Ok(None),
        }))
    })
}

/// Writes a copy of a file with more tags. Everything else in it is copied
/// unchanged, including tags that are not understood.
pub(crate) fn fill(from: &File, to: &File, gaps: &Gaps) -> Result<(), LabelError> {
    parsed(|| match tag_format(from)? {
        Some(Format::Mp3) => fill_mp3(from, to, gaps),
        Some(Format::Flac) => {
            let mut head = FlacHead::read(from)?;
            head.fill(gaps)?;
            head.write(from, to)
        }
        Some(Format::M4a) => {
            copy_from(from, 0, from.metadata()?.len(), &mut &*to)?;
            mp4::fill(to, gaps)
        }
        _ => Err("the format does not support tags".into()),
    })
}

/// Returns the parts of a file with the audio, in the formats that [`fill`]
/// supports.
pub(crate) fn sound_of(file: &File) -> Result<Vec<Range<u64>>, LabelError> {
    parsed(|| {
        let start = match tag_format(file)? {
            Some(Format::Mp3) => Id3Tag::read(file)?.sound,
            Some(Format::Flac) => FlacHead::read(file)?.sound,
            Some(Format::M4a) => return mp4::sound_of(file),
            _ => 0,
        };
        let sound = start..file.metadata()?.len();
        Ok(Vec::from([sound]))
    })
}

fn try_label(from: &Path, to: &Path, tags: &NewTags) -> Result<bool, Error> {
    let from = File::open(from)?;
    let work = match sniff(&from)? {
        Some(Format::Mp3) => label_mp3,
        Some(Format::Flac) => label_flac,
        Some(Format::M4a) => label_mp4,
        _ => return Ok(false),
    };
    let to = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(to)?;
    work(&from, &to, tags)?;
    to.sync_all()?;
    Ok(true)
}

/// Detects the format from the first bytes, for the formats that are downloaded.
pub(crate) fn sniff(file: &File) -> io::Result<Option<Format>> {
    let mut head = [0; 12];
    read_full(file, 0, &mut head)?;
    let tag = Id3Header::parse(&head);
    if let Some(tag) = &tag {
        head = [0; 12];
        read_full(file, tag.end(), &mut head)?;
    }
    Ok(match head {
        [b'f', b'L', b'a', b'C', ..] => Some(Format::Flac),
        [_, _, _, _, b'f', b't', b'y', b'p', ..] => Some(Format::M4a),
        [b'O', b'g', b'g', b'S', ..] => Some(Format::Ogg),
        [b'R', b'I', b'F', b'F', ..] => Some(Format::Wav),
        // The layer bits distinguish AAC from MP3.
        [0xFF, second, ..] if second & 0xF6 == 0xF0 => Some(Format::Aac),
        [0xFF, second, ..] if second & 0xE0 == 0xE0 => Some(Format::Mp3),
        _ => tag.map(|_| Format::Mp3),
    })
}

/// Copies `length` bytes of a file, starting at `at`.
fn copy_from(mut from: &File, at: u64, length: u64, to: &mut impl Write) -> io::Result<()> {
    from.seek(SeekFrom::Start(at))?;
    let copied = io::copy(&mut from.take(length), to)?;
    if copied < length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(())
}

// MP3: an ID3v2 tag at the start and an ID3v1 tag at the end.

const ID3_PADDING: usize = 1024;
/// No valid tag is longer than this.
const ID3_LIMIT: u32 = 64 * 1024 * 1024;
const OLD_TAG: usize = 128;

pub(crate) struct Id3Header {
    version: u8,
    flags: u8,
    /// The size without the header.
    size: u32,
}

impl Id3Header {
    pub fn parse(head: &[u8; 12]) -> Option<Self> {
        let [b'I', b'D', b'3', version, _, flags, a, b, c, d, ..] = *head else {
            return None;
        };
        let size = [a, b, c, d].iter().try_fold(0, |size, byte| {
            (*byte < 0x80).then(|| size << 7 | u32::from(*byte))
        })?;
        Some(Self {
            version,
            flags,
            size,
        })
    }

    /// The offset of the first byte after the tag.
    pub fn end(&self) -> u64 {
        // Version 2.4 can have a footer after the tag.
        let footer = if self.version == 4 && self.flags & 0x10 != 0 {
            10
        } else {
            0
        };
        10 + u64::from(self.size) + footer
    }
}

struct Id3Frame<'a> {
    id: [u8; 4],
    flags: [u8; 2],
    data: Cow<'a, [u8]>,
}

/// Splits a tag without its header into frames. In ID3v2.4, only seven bits of
/// each byte of a size are used.
fn id3_frames(mut tag: &[u8], version: u8) -> Vec<Id3Frame<'_>> {
    let mut frames = Vec::new();
    while let Some((&[a, b, c, d, s0, s1, s2, s3, f0, f1], rest)) = tag.split_first_chunk() {
        let id = [a, b, c, d];
        let known = |byte: &u8| byte.is_ascii_uppercase() || byte.is_ascii_digit();
        let size = match version {
            4 => [s0, s1, s2, s3]
                .iter()
                .fold(0, |size, byte| size << 7 | usize::from(*byte)),
            _ => u32::from_be_bytes([s0, s1, s2, s3]) as usize,
        };
        if !id.iter().all(known) || size > rest.len() {
            break;
        }
        let (data, rest) = rest.split_at(size);
        frames.push(Id3Frame {
            id,
            flags: [f0, f1],
            data: data.into(),
        });
        tag = rest;
    }
    frames
}

impl Id3Frame<'_> {
    fn new(id: &[u8; 4], data: Vec<u8>) -> Self {
        Self {
            id: *id,
            flags: [0; 2],
            data: data.into(),
        }
    }

    fn extra(&self) -> Option<Extra> {
        Some(match &self.id {
            b"TPE2" => Extra::AlbumArtist,
            b"TYER" | b"TDAT" | b"TDRC" => Extra::Date,
            b"TPOS" => Extra::Disc,
            b"USLT" => Extra::Lyrics,
            b"TCOM" => Extra::Composer,
            b"TEXT" => Extra::Lyricist,
            b"TXXX" => return named(&self.description()?),
            _ => return None,
        })
    }

    /// The name of a `TXXX` frame.
    fn description(&self) -> Option<String> {
        let (encoding, text) = self.data.split_first()?;
        if !matches!(encoding, 1 | 2) {
            let name = text.split(|byte| *byte == 0).next()?;
            return Some(String::from_utf8_lossy(name).into_owned());
        }
        let unit = match (encoding, text) {
            (1, [0xFF, 0xFE, ..]) => u16::from_le_bytes,
            _ => u16::from_be_bytes,
        };
        let units = text.as_chunks().0.iter().map(|pair| unit(*pair));
        let name: Vec<u16> = units.take_while(|unit| *unit != 0).collect();
        Some(
            String::from_utf16_lossy(&name)
                .trim_start_matches('\u{FEFF}')
                .into(),
        )
    }

    fn write(&self, version: u8, to: &mut impl Write) -> Result<(), Error> {
        let size = u32::try_from(self.data.len())?;
        to.write_all(&self.id)?;
        to.write_all(&match version {
            4 => id3_size(size)?,
            _ => size.to_be_bytes(),
        })?;
        to.write_all(&self.flags)?;
        to.write_all(&self.data)?;
        Ok(())
    }
}

/// Encodes a size with seven bits per byte.
fn id3_size(size: u32) -> Result<[u8; 4], Error> {
    if size >= 1 << 28 {
        return Err("the tags are too large".into());
    }
    Ok([21, 14, 7, 0].map(|shift| (size >> shift) as u8 & 0x7F))
}

/// UTF-16 with a byte order mark.
fn id3_wide(text: &str) -> impl Iterator<Item = u8> {
    let units = text.encode_utf16().flat_map(u16::to_le_bytes);
    [0xFF, 0xFE].into_iter().chain(units)
}

fn id3_text(id: &[u8; 4], text: &str) -> Id3Frame<'static> {
    // Always UTF-16, even for plain ASCII.
    Id3Frame::new(id, [1].into_iter().chain(id3_wide(text)).collect())
}

fn id3_extra(extra: Extra, text: &str, version: u8) -> Vec<Id3Frame<'static>> {
    let id = match extra {
        Extra::AlbumArtist => b"TPE2",
        Extra::Disc => b"TPOS",
        Extra::Composer => b"TCOM",
        Extra::Lyricist => b"TEXT",
        // ID3v2.3 has one frame for the year, and one for the day and the month.
        // Numbers are not written as UTF-16.
        Extra::Date => {
            let plain = |id, text: &str| Id3Frame::new(id, [b"\0", text.as_bytes()].concat());
            return match (version, &text.split('-').collect::<Vec<_>>()[..]) {
                (3, [year, month, day]) => vec![
                    plain(b"TYER", year),
                    plain(b"TDAT", &format!("{day}{month}")),
                ],
                _ => vec![plain(b"TDRC", text)],
            };
        }
        Extra::Lyrics => {
            // The language is unknown and the description empty.
            let start = b"\x01XXX\xFF\xFE\0\0".iter().copied();
            return vec![Id3Frame::new(
                b"USLT",
                start.chain(id3_wide(text)).collect(),
            )];
        }
        Extra::Gain | Extra::Peak | Extra::Arranger => {
            let name = [1].into_iter().chain(id3_wide(name_of(extra)));
            let data = name.chain([0, 0]).chain(id3_wide(text));
            return vec![Id3Frame::new(b"TXXX", data.collect())];
        }
    };
    vec![id3_text(id, text)]
}

fn id3_extras(gaps: &Gaps, version: u8) -> Vec<Id3Frame<'static>> {
    let gaps = gaps.iter();
    gaps.flat_map(|(extra, text)| id3_extra(*extra, text, version))
        .collect()
}

/// The tag at the start of an MP3 file.
struct Id3Tag {
    version: u8,
    /// The frames, without padding.
    frames: Vec<u8>,
    /// The offset of the audio.
    sound: u64,
}

impl Id3Tag {
    /// Fails if there is anything in the tag that could be lost when it is written
    /// again.
    fn read(file: &File) -> Result<Self, Error> {
        let mut head = [0; 12];
        read_full(file, 0, &mut head)?;
        let Some(header) = Id3Header::parse(&head) else {
            return Ok(Self {
                version: 3,
                frames: Vec::new(),
                sound: 0,
            });
        };
        if !matches!(header.version, 3 | 4) || header.flags != 0 {
            return Err("this version of the tag is not supported".into());
        }
        if header.size > ID3_LIMIT {
            return Err("the tag is too long".into());
        }
        let mut frames = vec![0; header.size as usize];
        if read_full(file, 10, &mut frames)? < frames.len() {
            return Err("the tag exceeds the file".into());
        }
        let known = id3_frames(&frames, header.version);
        let length = known.iter().map(|frame| 10 + frame.data.len()).sum();
        if frames[length..].iter().any(|byte| *byte != 0) {
            return Err("the tag is damaged".into());
        }
        frames.truncate(length);
        Ok(Self {
            version: header.version,
            frames,
            sound: header.end(),
        })
    }

    fn extras(&self) -> HashSet<Extra> {
        let frames = id3_frames(&self.frames, self.version);
        frames.iter().filter_map(Id3Frame::extra).collect()
    }
}

fn fill_mp3(from: &File, to: &File, gaps: &Gaps) -> Result<(), Error> {
    let tag = Id3Tag::read(from)?;
    let mut frames = tag.frames;
    for frame in id3_extras(gaps, tag.version) {
        frame.write(tag.version, &mut frames)?;
    }
    let mut out = BufWriter::new(to);
    out.write_all(&[b'I', b'D', b'3', tag.version, 0, 0])?;
    out.write_all(&id3_size(u32::try_from(frames.len() + ID3_PADDING)?)?)?;
    out.write_all(&frames)?;
    out.write_all(&[0; ID3_PADDING])?;
    copy_from(
        from,
        tag.sound,
        from.metadata()?.len() - tag.sound,
        &mut out,
    )?;
    out.flush()?;
    Ok(())
}

fn label_mp3(from: &File, to: &File, tags: &NewTags) -> Result<(), Error> {
    let length = from.metadata()?.len();
    let mut head = [0; 12];
    read_full(from, 0, &mut head)?;
    let header = Id3Header::parse(&head).filter(|tag| tag.end() <= length);
    let sound = header.as_ref().map_or(0, Id3Header::end);
    let old = match &header {
        Some(tag) if tag.size > ID3_LIMIT => return Err("the tag is too long".into()),
        Some(tag) if tag.version == 3 && tag.flags == 0 => {
            let mut bytes = vec![0; tag.size as usize];
            read_full(from, 10, &mut bytes)?;
            bytes
        }
        Some(_) => converted_tag(from)?,
        None => Vec::new(),
    };

    let mut frames = id3_frames(&old, 3);
    let number = match tags.number {
        0 => String::new(),
        number => number.to_string(),
    };
    let texts = [
        (b"TALB", tags.album),
        (b"TIT2", tags.title),
        (b"TPE1", tags.artist),
        (b"TPOS", tags.disc),
        (b"TRCK", &number),
    ];
    let new = |id: &[u8; 4]| texts.iter().any(|(of, text)| *of == id && !text.is_empty());
    frames.retain(|frame| {
        let comment = matches!(&frame.id, b"COMM" | b"TXXX");
        !(new(&frame.id) || comment && tags.note.is_some())
    });
    let year: Vec<_> = frames
        .extract_if(.., |frame| frame.id == *b"TYER")
        .collect();
    if let Some(note) = tags.note {
        let data = [b"\0XXX\0", note.as_bytes()].concat();
        frames.push(Id3Frame::new(b"COMM", data));
    }
    for (id, text) in texts.iter().filter(|(_, text)| !text.is_empty()) {
        frames.push(id3_text(id, text));
    }
    if let Some(cover) = tags.cover {
        // The type is always JPEG, whatever the data is.
        let data = [b"\0image/jpeg\0\x06\0", cover].concat();
        let picture = Id3Frame::new(b"APIC", data);
        match frames.iter_mut().find(|frame| frame.id == *b"APIC") {
            Some(old) => *old = picture,
            None => frames.push(picture),
        }
    }
    frames.extend(year);
    if let Some(extra) = tags.extra {
        let present = frames.iter().filter_map(Id3Frame::extra).collect();
        frames.extend(id3_extras(&extra.gaps(&present), 3));
    }

    let size: usize = frames.iter().map(|frame| 10 + frame.data.len()).sum();
    let mut out = BufWriter::new(to);
    out.write_all(b"ID3\x03\0\0")?;
    out.write_all(&id3_size(u32::try_from(size + ID3_PADDING)?)?)?;
    for frame in &frames {
        frame.write(3, &mut out)?;
    }
    out.write_all(&[0; ID3_PADDING])?;

    let mut last = [0; OLD_TAG];
    let mut end = length;
    if length - sound >= OLD_TAG as u64 {
        read_full(from, length - OLD_TAG as u64, &mut last)?;
    }
    if last.starts_with(b"TAG") {
        end -= OLD_TAG as u64;
    } else {
        last = [0; OLD_TAG];
        last[..3].copy_from_slice(b"TAG");
        last[OLD_TAG - 1] = 0xFF;
    }
    fill_old_tag(&mut last, tags);
    copy_from(from, sound, end - sound, &mut out)?;
    out.write_all(&last)?;
    out.flush()?;
    Ok(())
}

/// Converts a tag of another version to ID3v2.3 frames.
fn converted_tag(from: &File) -> Result<Vec<u8>, Error> {
    let options = ParseOptions::new().read_properties(false).to_owned();
    let mut from = BufReader::new(from);
    from.rewind()?;
    let mut file = MpegFile::read_from(&mut from, options)?;
    let mut tag: Id3v2Tag = file.remove_id3v2().unwrap_or_default();
    // Flags such as restrictions only apply to the old version.
    tag.set_flags(Default::default());
    let mut bytes = Vec::new();
    tag.dump_to(&mut bytes, WriteOptions::new().use_id3v23(true))?;
    bytes.drain(..bytes.len().min(10));
    Ok(bytes)
}

/// Fills in the empty fields of the ID3v1 tag, which has little room and only
/// supports Latin-1.
fn fill_old_tag(tag: &mut [u8; OLD_TAG], tags: &NewTags) {
    let fields = [
        (3..33, tags.title),
        (33..63, tags.artist),
        (63..93, tags.album),
        // The byte after it is zero, which marks the next byte as the track number.
        (97..125, tags.note.unwrap_or("")),
    ];
    for (place, text) in fields {
        let latin: Option<Vec<u8>> = text.chars().map(|c| u8::try_from(c).ok()).collect();
        let empty = tag[place.clone()]
            .iter()
            .all(|byte| matches!(byte, 0 | b' '));
        if let Some(latin) = latin.filter(|latin| empty && !latin.is_empty()) {
            let field = &mut tag[place];
            let count = latin.len().min(field.len());
            field.fill(0);
            field[..count].copy_from_slice(&latin[..count]);
        }
    }
    if let (Ok(number), [0, 0]) = (u8::try_from(tags.number), [tag[125], tag[126]]) {
        tag[126] = number;
    }
}

// FLAC: metadata blocks before the audio.

const COMMENTS: u8 = 4;
const PADDING: u8 = 1;
const PICTURE: u8 = 6;
/// The maximum size of a block.
const BLOCK_LIMIT: usize = (1 << 24) - 1;
/// The padding to add if there was not enough room.
const NEW_PADDING: usize = 4096;

/// Everything before the audio of a FLAC file.
struct FlacHead {
    /// The offset of the first block.
    start: u64,
    /// The kinds and contents of the blocks, without the padding.
    blocks: Vec<(u8, Vec<u8>)>,
    /// The offset of the audio.
    sound: u64,
}

impl FlacHead {
    fn read(file: &File) -> Result<Self, Error> {
        let length = file.metadata()?.len();
        let mut head = [0; 12];
        read_full(file, 0, &mut head)?;
        // Some programs write an ID3 tag before the FLAC data.
        let start = Id3Header::parse(&head).map_or(0, |tag| tag.end()) + 4;
        let mut blocks = Vec::new();
        let mut at = start;
        loop {
            let mut head = [0; 4];
            if read_full(file, at, &mut head)? < 4 {
                return Err("the metadata blocks have no end".into());
            }
            let [kind, a, b, c] = head;
            let size = u32::from_be_bytes([0, a, b, c]);
            at += 4;
            if at + u64::from(size) > length {
                return Err("a metadata block exceeds the file".into());
            }
            if kind & 0x7F != PADDING {
                let mut data = vec![0; size as usize];
                read_full(file, at, &mut data)?;
                blocks.push((kind & 0x7F, data));
            }
            at += u64::from(size);
            if kind & 0x80 != 0 {
                break;
            }
        }
        Ok(Self {
            start,
            blocks,
            sound: at,
        })
    }

    /// The block with the comments. Added if there is none.
    fn comments(&mut self) -> &mut Vec<u8> {
        let is_there = |(kind, _): &(u8, Vec<u8>)| *kind == COMMENTS;
        let at = self.blocks.iter().position(is_there).unwrap_or_else(|| {
            self.blocks.push((COMMENTS, vec![0; 8]));
            self.blocks.len() - 1
        });
        &mut self.blocks[at].1
    }

    fn extras(&mut self) -> Result<HashSet<Extra>, Error> {
        let comments = Comments::parse(self.comments())?;
        let names = comments.list.iter().map(|(name, _)| name);
        let extras = names.filter_map(|name| named(str::from_utf8(name).ok()?));
        Ok(extras.collect())
    }

    /// Appends comments and leaves the others as they are.
    fn fill(&mut self, gaps: &Gaps) -> Result<(), Error> {
        let old = self.comments();
        let Comments { vendor, list, rest } = Comments::parse(old)?;
        let count = 4 + vendor.len();
        let mut new = old[..old.len() - rest.len()].to_vec();
        let all = u32::try_from(list.len() + gaps.len())?;
        new[count..count + 4].copy_from_slice(&all.to_le_bytes());
        for (extra, text) in gaps {
            add_comment(&mut new, name_of(*extra).as_bytes(), text.as_bytes())?;
        }
        new.extend(rest);
        *old = new;
        Ok(())
    }

    /// Writes a copy of a file with these blocks. The size stays the same if there
    /// was enough padding.
    fn write(&self, from: &File, to: &File) -> Result<(), Error> {
        let used: usize = self.blocks.iter().map(|(_, data)| 4 + data.len()).sum();
        let room = usize::try_from(self.sound - self.start)?;
        let padding = match room.checked_sub(used + 4) {
            Some(left) if left <= BLOCK_LIMIT => left,
            _ => NEW_PADDING,
        };
        let mut out = BufWriter::new(to);
        copy_from(from, 0, self.start, &mut out)?;
        for (kind, data) in &self.blocks {
            if data.len() > BLOCK_LIMIT {
                return Err("a metadata block is too large".into());
            }
            out.write_all(&(u32::from(*kind) << 24 | data.len() as u32).to_be_bytes())?;
            out.write_all(data)?;
        }
        let last = u32::from(0x80 | PADDING) << 24 | padding as u32;
        out.write_all(&last.to_be_bytes())?;
        io::copy(&mut io::repeat(0).take(padding as u64), &mut out)?;
        let length = from.metadata()?.len();
        copy_from(from, self.sound, length - self.sound, &mut out)?;
        out.flush()?;
        Ok(())
    }
}

fn label_flac(from: &File, to: &File, tags: &NewTags) -> Result<(), Error> {
    let mut head = FlacHead::read(from)?;
    let comments = head.comments();
    *comments = new_comments(comments, tags)?;
    if let Some(cover) = tags.cover {
        head.blocks.retain(|(kind, _)| *kind != PICTURE);
        let mime = b"image/jpeg";
        let mut data = Vec::with_capacity(42 + cover.len());
        // Picture type 3 is the front cover.
        data.extend(3_u32.to_be_bytes());
        data.extend((mime.len() as u32).to_be_bytes());
        data.extend(mime);
        // No description, dimensions or color information.
        data.extend([0; 20]);
        data.extend(u32::try_from(cover.len())?.to_be_bytes());
        data.extend(cover);
        head.blocks.push((PICTURE, data));
    }
    if let Some(extra) = tags.extra {
        let gaps = extra.gaps(&head.extras()?);
        head.fill(&gaps)?;
    }
    head.write(from, to)
}

/// The content of the block with the comments.
struct Comments<'a> {
    vendor: &'a [u8],
    /// Names and values.
    list: Vec<(&'a [u8], &'a [u8])>,
    /// What follows the last comment, which should be nothing.
    rest: &'a [u8],
}

impl<'a> Comments<'a> {
    fn parse(mut data: &'a [u8]) -> Result<Self, Error> {
        fn number(from: &mut &[u8]) -> Option<usize> {
            let (number, rest) = from.split_first_chunk()?;
            *from = rest;
            Some(u32::from_le_bytes(*number) as usize)
        }
        fn text<'a>(from: &mut &'a [u8]) -> Option<&'a [u8]> {
            let length = number(from)?;
            let (text, rest) = from.split_at_checked(length)?;
            *from = rest;
            Some(text)
        }
        const DAMAGED: &str = "the comments are damaged";
        let vendor = text(&mut data).ok_or(DAMAGED)?;
        let count = number(&mut data).ok_or(DAMAGED)?;
        let mut list = Vec::new();
        for _ in 0..count {
            let comment = text(&mut data).ok_or(DAMAGED)?;
            let split = comment.iter().position(|byte| *byte == b'=');
            let (name, value) = comment.split_at(split.ok_or(DAMAGED)?);
            list.push((name, &value[1..]));
        }
        Ok(Self {
            vendor,
            list,
            rest: data,
        })
    }
}

fn add_comment(to: &mut Vec<u8>, name: &[u8], value: &[u8]) -> Result<(), Error> {
    to.extend(u32::try_from(name.len() + 1 + value.len())?.to_le_bytes());
    to.extend(name);
    to.push(b'=');
    to.extend(value);
    Ok(())
}

fn new_comments(old: &[u8], tags: &NewTags) -> Result<Vec<u8>, Error> {
    let old = Comments::parse(old)?;
    let mut comments: Vec<(Vec<u8>, &[u8])> = (old.list.iter())
        .map(|(name, value)| (name.to_ascii_uppercase(), *value))
        .collect();
    let number = match tags.number {
        0 => String::new(),
        number => number.to_string(),
    };
    let new = [
        ("ALBUM", tags.album),
        ("ARTIST", tags.artist),
        ("DESCRIPTION", tags.note.unwrap_or("")),
        ("TITLE", tags.title),
        ("TRACKNUMBER", &number),
    ];
    for (name, value) in new.into_iter().filter(|(_, value)| !value.is_empty()) {
        comments.retain(|(of, _)| of != name.as_bytes());
        comments.push((name.into(), value.as_bytes()));
    }
    // The sort is stable, so repeated names keep their order.
    comments.sort_by(|(a, _), (b, _)| a.cmp(b));

    let mut data = Vec::new();
    data.extend(u32::try_from(old.vendor.len())?.to_le_bytes());
    data.extend(old.vendor);
    data.extend(u32::try_from(comments.len())?.to_le_bytes());
    for (name, value) in &comments {
        add_comment(&mut data, name, value)?;
    }
    Ok(data)
}

// MP4: the tags are inside the file, and everything after them moves.

fn label_mp4(from: &File, mut to: &File, tags: &NewTags) -> Result<(), Error> {
    copy_from(from, 0, from.metadata()?.len(), &mut to)?;
    let mut to = to.try_clone()?;
    to.rewind()?;
    let options = ParseOptions::new().read_properties(false).to_owned();
    let mut file = Mp4File::read_from(&mut BufReader::new(&to), options)?;
    let mut tag = file.remove_ilst().unwrap_or_default();
    let texts = [
        (*b"\xA9nam", tags.title),
        (*b"\xA9ART", tags.artist),
        (*b"\xA9alb", tags.album),
        (*b"\xA9cmt", tags.note.unwrap_or("")),
    ];
    for (id, value) in texts.into_iter().filter(|(_, value)| !value.is_empty()) {
        let value = AtomData::UTF8(value.into());
        tag.replace_atom(Atom::new(AtomIdent::Fourcc(id), value));
    }
    if tags.number > 0 {
        tag.remove_track();
        tag.set_track(tags.number);
    }
    if let Some(cover) = tags.cover {
        tag.remove_pictures();
        let cover = Picture::unchecked(cover.to_vec())
            .pic_type(PictureType::Other)
            .mime_type(MimeType::Jpeg);
        tag.insert_picture(cover.build());
    }
    to.rewind()?;
    tag.save_to(&mut to, WriteOptions::new())?;
    if let Some(extra) = tags.extra {
        mp4::fill(&to, &extra.gaps(&mp4::extras_of(&to)?))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
