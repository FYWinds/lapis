//! Writing tags into downloaded files, the same as the service's client does:
//! that and other programs know the files again by them.
//!
//! What is already in a file stays there, unless there is something new in its
//! place.

use std::{
    borrow::Cow,
    fmt,
    fs::{self, File, OpenOptions},
    io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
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
    ncm::read_full,
    tags::{Format, guarded},
};

/// What to write into a file. Empty texts and zeros leave what is there.
#[derive(Debug, Clone, Copy, Default)]
pub struct NewTags<'a> {
    pub title: &'a str,
    /// All of them, in one text.
    pub artist: &'a str,
    pub album: &'a str,
    pub number: u32,
    /// Only MP3 files get it, the way the service words it.
    pub disc: &'a str,
    /// See [`Note::text`](crate::Note::text).
    pub note: Option<&'a str>,
    pub cover: Option<&'a [u8]>,
}

type Error = Box<dyn std::error::Error + Send + Sync>;

#[derive(Debug)]
pub struct LabelError(Error);

impl LabelError {
    /// What went wrong with the disk, if it was that.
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

/// Makes a copy of a file with these tags. False if it is of a kind that gets
/// none; then there is no copy, and neither after a failure.
///
/// Uses the disk while the caller waits.
pub fn label(from: &Path, to: &Path, tags: &NewTags) -> Result<bool, LabelError> {
    let result = guarded(|| try_label(from, to, tags));
    let result = result.unwrap_or_else(|| Err("the parser failed badly".into()));
    if result.is_err() {
        // It is half of a file, if anything.
        let _ = fs::remove_file(to);
    }
    result.map_err(LabelError)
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

/// What a file is by its first bytes, for the kinds that are downloaded.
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
        // The two are told apart by the layer.
        [0xFF, second, ..] if second & 0xF6 == 0xF0 => Some(Format::Aac),
        [0xFF, second, ..] if second & 0xE0 == 0xE0 => Some(Format::Mp3),
        _ => tag.map(|_| Format::Mp3),
    })
}

/// Copies what is left of a file from a place on.
fn copy_from(mut from: &File, at: u64, length: u64, to: &mut impl Write) -> io::Result<()> {
    from.seek(SeekFrom::Start(at))?;
    let copied = io::copy(&mut from.take(length), to)?;
    if copied < length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(())
}

// MP3: an ID3v2 tag in front and an ID3v1 tag at the end.

const ID3_PADDING: usize = 1024;
/// A tag this long is nonsense.
const ID3_LIMIT: u32 = 64 * 1024 * 1024;
const OLD_TAG: usize = 128;

pub(crate) struct Id3Header {
    version: u8,
    flags: u8,
    /// Without the header.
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

    /// Where what comes after the tag begins.
    pub fn end(&self) -> u64 {
        // The newest version can have another one at its end.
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

/// The frames of a tag of version 2.3, without its header.
fn id3_frames(mut tag: &[u8]) -> Vec<Id3Frame<'_>> {
    let mut frames = Vec::new();
    while let Some((&[a, b, c, d, s0, s1, s2, s3, f0, f1], rest)) = tag.split_first_chunk() {
        let id = [a, b, c, d];
        let known = |byte: &u8| byte.is_ascii_uppercase() || byte.is_ascii_digit();
        let size = u32::from_be_bytes([s0, s1, s2, s3]) as usize;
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

fn id3_text(id: &[u8; 4], text: &str) -> Id3Frame<'static> {
    // UTF-16 with its mark, also for what would not need it.
    let mut data = vec![1, 0xFF, 0xFE];
    data.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    Id3Frame {
        id: *id,
        flags: [0; 2],
        data: data.into(),
    }
}

fn label_mp3(from: &File, to: &File, tags: &NewTags) -> Result<(), Error> {
    let length = from.metadata()?.len();
    let mut head = [0; 12];
    read_full(from, 0, &mut head)?;
    let header = Id3Header::parse(&head).filter(|tag| tag.end() <= length);
    let sound = header.as_ref().map_or(0, Id3Header::end);
    let old = match &header {
        Some(tag) if tag.size > ID3_LIMIT => return Err("a tag without end".into()),
        Some(tag) if tag.version == 3 && tag.flags == 0 => {
            let mut bytes = vec![0; tag.size as usize];
            read_full(from, 10, &mut bytes)?;
            bytes
        }
        Some(_) => converted_tag(from)?,
        None => Vec::new(),
    };

    let mut frames = id3_frames(&old);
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
        frames.push(Id3Frame {
            id: *b"COMM",
            flags: [0; 2],
            data: data.into(),
        });
    }
    for (id, text) in texts.iter().filter(|(_, text)| !text.is_empty()) {
        frames.push(id3_text(id, text));
    }
    if let Some(cover) = tags.cover {
        // A JPEG by name, whatever it is.
        let data = [b"\0image/jpeg\0\x06\0", cover].concat();
        let picture = Id3Frame {
            id: *b"APIC",
            flags: [0; 2],
            data: data.into(),
        };
        match frames.iter_mut().find(|frame| frame.id == *b"APIC") {
            Some(old) => *old = picture,
            None => frames.push(picture),
        }
    }
    frames.extend(year);

    let size: usize = frames.iter().map(|frame| 10 + frame.data.len()).sum();
    let size = u32::try_from(size + ID3_PADDING)
        .ok()
        .filter(|size| *size < 1 << 28)
        .ok_or("too much for a tag")?;
    let mut out = BufWriter::new(to);
    out.write_all(b"ID3\x03\0\0")?;
    out.write_all(&[21, 14, 7, 0].map(|shift| (size >> shift) as u8 & 0x7F))?;
    for frame in &frames {
        out.write_all(&frame.id)?;
        out.write_all(&(frame.data.len() as u32).to_be_bytes())?;
        out.write_all(&frame.flags)?;
        out.write_all(&frame.data)?;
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

/// A tag of another version, as frames of version 2.3.
fn converted_tag(from: &File) -> Result<Vec<u8>, Error> {
    let options = ParseOptions::new().read_properties(false).to_owned();
    let mut from = BufReader::new(from);
    from.rewind()?;
    let mut file = MpegFile::read_from(&mut from, options)?;
    let mut tag: Id3v2Tag = file.remove_id3v2().unwrap_or_default();
    // Its restrictions and the like are of the old version, too.
    tag.set_flags(Default::default());
    let mut bytes = Vec::new();
    tag.dump_to(&mut bytes, WriteOptions::new().use_id3v23(true))?;
    bytes.drain(..bytes.len().min(10));
    Ok(bytes)
}

/// The old tag has little room and only Latin letters. What it says already
/// stays.
fn fill_old_tag(tag: &mut [u8; OLD_TAG], tags: &NewTags) {
    let fields = [
        (3..33, tags.title),
        (33..63, tags.artist),
        (63..93, tags.album),
        // The byte after it is zero, to say that the next is the number.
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

// FLAC: blocks in front of the sound.

const COMMENTS: u8 = 4;
const PADDING: u8 = 1;
const PICTURE: u8 = 6;
/// What a block can hold.
const BLOCK_LIMIT: usize = (1 << 24) - 1;
/// How much room is left when there was too little.
const NEW_PADDING: usize = 4096;

fn label_flac(from: &File, to: &File, tags: &NewTags) -> Result<(), Error> {
    let length = from.metadata()?.len();
    let mut head = [0; 12];
    read_full(from, 0, &mut head)?;
    // Other programs put a tag of another kind in front.
    let start = Id3Header::parse(&head).map_or(0, |tag| tag.end()) + 4;

    let mut blocks = Vec::new();
    let mut at = start;
    loop {
        let mut head = [0; 4];
        if read_full(from, at, &mut head)? < 4 {
            return Err("the blocks have no end".into());
        }
        let [kind, a, b, c] = head;
        let size = u32::from_be_bytes([0, a, b, c]);
        at += 4;
        if at + u64::from(size) > length {
            return Err("a block goes beyond the end".into());
        }
        match kind & 0x7F {
            PADDING => {}
            PICTURE if tags.cover.is_some() => {}
            kind => {
                let mut data = vec![0; size as usize];
                read_full(from, at, &mut data)?;
                blocks.push((kind, data));
            }
        }
        at += u64::from(size);
        if kind & 0x80 != 0 {
            break;
        }
    }
    let sound = at;

    match blocks.iter_mut().find(|(kind, _)| *kind == COMMENTS) {
        Some((_, comments)) => *comments = new_comments(comments, tags)?,
        None => blocks.push((COMMENTS, new_comments(&[0; 8], tags)?)),
    }
    if let Some(cover) = tags.cover {
        let mime = b"image/jpeg";
        let mut data = Vec::with_capacity(42 + cover.len());
        // The cover, not one of the other kinds of picture.
        data.extend(3_u32.to_be_bytes());
        data.extend((mime.len() as u32).to_be_bytes());
        data.extend(mime);
        // No description, and nothing about its size and colours.
        data.extend([0; 20]);
        data.extend(u32::try_from(cover.len())?.to_be_bytes());
        data.extend(cover);
        blocks.push((PICTURE, data));
    }

    let used: usize = blocks.iter().map(|(_, data)| 4 + data.len()).sum();
    let room = usize::try_from(sound - start)?;
    let padding = match room.checked_sub(used + 4) {
        Some(left) if left <= BLOCK_LIMIT => left,
        _ => NEW_PADDING,
    };
    let mut out = BufWriter::new(to);
    copy_from(from, 0, start, &mut out)?;
    for (kind, data) in &blocks {
        if data.len() > BLOCK_LIMIT {
            return Err("too much for a block".into());
        }
        out.write_all(&(u32::from(*kind) << 24 | data.len() as u32).to_be_bytes())?;
        out.write_all(data)?;
    }
    let last = u32::from(0x80 | PADDING) << 24 | padding as u32;
    out.write_all(&last.to_be_bytes())?;
    io::copy(&mut io::repeat(0).take(padding as u64), &mut out)?;
    copy_from(from, sound, length - sound, &mut out)?;
    out.flush()?;
    Ok(())
}

fn new_comments(old: &[u8], tags: &NewTags) -> Result<Vec<u8>, Error> {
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
    let mut rest = old;
    let vendor = text(&mut rest).ok_or("the comments are damaged")?;
    let count = number(&mut rest).ok_or("the comments are damaged")?;
    let mut comments = Vec::new();
    for _ in 0..count {
        let comment = text(&mut rest).ok_or("the comments are damaged")?;
        let split = comment.iter().position(|byte| *byte == b'=');
        let (key, value) = comment.split_at(split.ok_or("the comments are damaged")?);
        comments.push((key.to_ascii_uppercase(), value[1..].to_vec()));
    }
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
    for (key, value) in new.into_iter().filter(|(_, value)| !value.is_empty()) {
        comments.retain(|(of, _)| of != key.as_bytes());
        comments.push((key.into(), value.into()));
    }
    // Several of one kind stay in their order.
    comments.sort_by(|(a, _), (b, _)| a.cmp(b));

    let mut data = Vec::new();
    let length = |of: usize| u32::try_from(of).map(u32::to_le_bytes);
    data.extend(length(vendor.len())?);
    data.extend(vendor);
    data.extend(length(comments.len())?);
    for (key, value) in &comments {
        data.extend(length(key.len() + 1 + value.len())?);
        data.extend(key);
        data.push(b'=');
        data.extend(value);
    }
    Ok(data)
}

// MP4: the tags are somewhere inside, and what comes after them moves.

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
    Ok(())
}

#[cfg(test)]
mod tests;
