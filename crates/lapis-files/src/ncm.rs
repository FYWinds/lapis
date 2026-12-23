//! The service's own container: an audio file, scrambled, behind its cover and
//! a record of which song it is.
//!
//! The key is part of the format, the same for everybody. What scrambles a byte
//! of the sound depends only on where it is, so a reader can start anywhere.

use std::{
    fmt,
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    os::windows::fs::FileExt,
    path::Path,
    sync::LazyLock,
    task::{Context, Poll},
};

use aes::{
    Aes128,
    cipher::{Array, BlockCipherDecrypt, BlockCipherEncrypt, KeyInit, array::sizes::U16},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use lapis_audio::ByteSource;

use crate::label::Id3Header;

const MAGIC: &[u8; 8] = b"CTENFDAM";
const VERSION: u8 = 1;
const FLAG: u8 = 0x70;
static BOX_KEY: LazyLock<[u8; 16]> = LazyLock::new(|| fixed_key("aHpIUkFtc281a0luYmF4Vw=="));
const BOX_MASK: u8 = 0x64;
const BOX_LIMIT: u32 = 1000;
const NOTE_MASK: u8 = 0x63;
const NOTE_LIMIT: u32 = 20 * 1024 * 1024;
const COVER_LIMIT: u32 = 32 * 1024 * 1024;
const COVER_MARK: u8 = 1;
/// In front of the key proper.
const KEY_PREFIX: &[u8] = b"neteasecloudmusic";
/// The key is some digits and this.
static KEY_REST: LazyLock<Vec<u8>> = LazyLock::new(|| {
    fixed(
        "RTdmVDQ5eDdkb2Y5T0tDZ2c5Y2R2aEV1ZXp5M2laQ0wxbkZ2QkZkMVQ0dVNrdEFKS213WlhzaWpQYmlqbGlpb25WVVhYZzlwbFRiWEVjbEFFOUxi",
    )
});

/// What the service has fixed, the same for everybody. In base64, so that nobody
/// comes upon it by searching for it.
fn fixed(text: &str) -> Vec<u8> {
    STANDARD.decode(text).expect("it is written in the source")
}

pub(crate) fn fixed_key(text: &str) -> [u8; 16] {
    fixed(text).try_into().expect("a block")
}

#[derive(Debug)]
pub enum NcmError {
    Io(io::Error),
    /// Another kind of file.
    NotNcm,
    /// It says it is one, and this is wrong with it.
    Damaged(&'static str),
}

impl fmt::Display for NcmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(f),
            Self::NotNcm => f.write_str("not an .ncm file"),
            Self::Damaged(why) => write!(f, "a damaged .ncm file: {why}"),
        }
    }
}

impl std::error::Error for NcmError {}

impl From<io::Error> for NcmError {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::UnexpectedEof => Self::Damaged("it ends too early"),
            _ => Self::Io(error),
        }
    }
}

impl From<NcmError> for io::Error {
    fn from(error: NcmError) -> Self {
        match error {
            NcmError::Io(error) => error,
            other => Self::new(io::ErrorKind::InvalidData, other),
        }
    }
}

/// An open `.ncm` file. The positions here are those of the sound in it.
pub struct NcmFile {
    file: File,
    key: Box<[u8]>,
    note: Option<Box<str>>,
    /// Where the cover is and its length.
    cover: (u64, u32),
    /// Where the sound is and its length.
    start: u64,
    size: u64,
    mask: [u8; 256],
}

impl NcmFile {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, NcmError> {
        Self::new(File::open(path)?)
    }

    pub fn new(mut file: File) -> Result<Self, NcmError> {
        let length = file.metadata()?.len();
        file.rewind()?;
        let mut head = Head {
            file: &file,
            left: length,
            crc: crc32fast::Hasher::new(),
        };
        let start = head.take::<14>().map_err(|error| match error {
            NcmError::Damaged(_) => NcmError::NotNcm,
            other => other,
        })?;
        if !start.starts_with(MAGIC) {
            return Err(NcmError::NotNcm);
        }
        if start[8] != VERSION {
            return Err(NcmError::Damaged("an unknown version"));
        }
        let key_length = u32::from_le_bytes([start[10], start[11], start[12], start[13]]);
        if !(1..=BOX_LIMIT).contains(&key_length) {
            return Err(NcmError::Damaged("the length of the key"));
        }
        let mut key = head.bytes(key_length)?;
        key.iter_mut().for_each(|byte| *byte ^= BOX_MASK);
        let key = open_blocks(&BOX_KEY, key).ok_or(NcmError::Damaged("the key"))?;
        let key = key.strip_prefix(KEY_PREFIX).filter(|key| !key.is_empty());
        let key: Box<[u8]> = key.ok_or(NcmError::Damaged("the key"))?.into();

        let note_length = u32::from_le_bytes(head.take()?);
        if note_length > NOTE_LIMIT {
            return Err(NcmError::Damaged("the length of the note"));
        }
        let mut note = head.bytes(note_length)?;
        let crc = head.crc.clone().finalize();
        if u32::from_le_bytes(head.take()?) != crc {
            return Err(NcmError::Damaged("the checksum"));
        }
        note.iter_mut().for_each(|byte| *byte ^= NOTE_MASK);

        let [mark, a, b, c, d, e, f, g, h] = head.take()?;
        let area = u32::from_le_bytes([a, b, c, d]);
        let cover = u32::from_le_bytes([e, f, g, h]);
        if mark != COVER_MARK || area < cover || u64::from(area) > head.left {
            return Err(NcmError::Damaged("the cover"));
        }
        let cover_at = length - head.left;
        let start = cover_at + u64::from(area);
        Ok(Self {
            mask: mask(&key),
            key,
            note: String::from_utf8(note)
                .ok()
                .filter(|note| !note.is_empty())
                .map(Into::into),
            cover: (cover_at, cover),
            start,
            size: length - start,
            file,
        })
    }

    /// The bytes of the sound.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// Reads the sound from any place on, less than asked for only at its end.
    pub fn read_at(&self, at: u64, buf: &mut [u8]) -> io::Result<usize> {
        let Some(left) = self.size.checked_sub(at) else {
            return Ok(0);
        };
        let wanted = buf.len().min(usize::try_from(left).unwrap_or(usize::MAX));
        let count = read_full(&self.file, self.start + at, &mut buf[..wanted])?;
        // Only the lowest byte counts.
        let mut place = at as u8;
        for byte in &mut buf[..count] {
            *byte ^= self.mask[usize::from(place)];
            place = place.wrapping_add(1);
        }
        Ok(count)
    }

    /// Which song it is; [`Note::parse`](crate::note::Note::parse) reads it.
    pub fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }

    /// The picture, a JPEG or a PNG.
    pub fn cover(&self) -> io::Result<Option<Vec<u8>>> {
        let (at, length) = self.cover;
        if length == 0 || length > COVER_LIMIT {
            return Ok(None);
        }
        let mut cover = vec![0; length as usize];
        if read_full(&self.file, at, &mut cover)? < cover.len() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(Some(cover))
    }

    /// What the sound is scrambled with.
    pub fn key(&self) -> &[u8] {
        &self.key
    }
}

/// Like `read_exact`, but the end of the file is no error.
pub(crate) fn read_full(file: &File, mut at: u64, mut buf: &mut [u8]) -> io::Result<usize> {
    let mut count = 0;
    while !buf.is_empty() {
        match file.seek_read(buf, at) {
            Ok(0) => break,
            Ok(read) => {
                count += read;
                at += read as u64;
                buf = &mut buf[read..];
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(count)
}

/// Reads the front of a file. Lengths come from the file itself, so nothing is
/// made room for that cannot be there.
struct Head<'a> {
    file: &'a File,
    left: u64,
    crc: crc32fast::Hasher,
}

impl Head<'_> {
    fn take<const N: usize>(&mut self) -> Result<[u8; N], NcmError> {
        let mut bytes = [0; N];
        self.fill(&mut bytes)?;
        Ok(bytes)
    }

    fn bytes(&mut self, length: u32) -> Result<Vec<u8>, NcmError> {
        if u64::from(length) > self.left {
            return Err(NcmError::Damaged("it ends too early"));
        }
        let mut bytes = vec![0; length as usize];
        self.fill(&mut bytes)?;
        Ok(bytes)
    }

    fn fill(&mut self, bytes: &mut [u8]) -> Result<(), NcmError> {
        self.file.read_exact(bytes)?;
        self.crc.update(bytes);
        self.left = self.left.saturating_sub(bytes.len() as u64);
        Ok(())
    }
}

/// A new key, different for every file.
pub fn new_key() -> Vec<u8> {
    let mut key = Vec::with_capacity(15 + KEY_REST.len());
    for _ in 0..3 {
        key.extend(fastrand::u16(..=0x7FFF).to_string().bytes());
    }
    key.extend(&*KEY_REST);
    key
}

/// Writes a whole `.ncm` file around the sound. `note` says which song it is;
/// see [`Note::text`](crate::note::Note::text).
pub fn write(
    mut out: impl Write,
    key: &[u8],
    note: &str,
    cover: &[u8],
    mut sound: impl Read,
) -> io::Result<()> {
    let too_long = |_| io::Error::from(io::ErrorKind::InvalidInput);
    let mut head = Vec::with_capacity(256 + note.len());
    head.extend(MAGIC);
    head.extend([VERSION, FLAG]);

    let mut sealed = seal_blocks(&BOX_KEY, [KEY_PREFIX, key].concat());
    sealed.iter_mut().for_each(|byte| *byte ^= BOX_MASK);
    let length = u32::try_from(sealed.len()).map_err(too_long)?;
    if key.is_empty() || length > BOX_LIMIT {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    head.extend(length.to_le_bytes());
    head.extend(sealed);

    let length = u32::try_from(note.len()).map_err(too_long)?;
    head.extend(length.to_le_bytes());
    head.extend(note.bytes().map(|byte| byte ^ NOTE_MASK));
    head.extend(crc32fast::hash(&head).to_le_bytes());

    head.push(COVER_MARK);
    let length = u32::try_from(cover.len()).map_err(too_long)?;
    head.extend(length.to_le_bytes());
    head.extend(length.to_le_bytes());
    out.write_all(&head)?;
    out.write_all(cover)?;

    let mask = mask(key);
    let mut buffer = vec![0; 64 * 1024];
    let mut place = 0_u8;
    loop {
        let count = match sound.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        for byte in &mut buffer[..count] {
            *byte ^= mask[usize::from(place)];
            place = place.wrapping_add(1);
        }
        out.write_all(&buffer[..count])?;
    }
    out.flush()
}

/// What the bytes of the sound are combined with, over and over.
fn mask(key: &[u8]) -> [u8; 256] {
    let state = state(key);
    std::array::from_fn(|place| {
        let a = (place as u8).wrapping_add(1);
        let first = state[usize::from(a)];
        let second = state[usize::from(first.wrapping_add(a))];
        state[usize::from(first.wrapping_add(second))]
    })
}

fn state(key: &[u8]) -> [u8; 256] {
    let mut state: [u8; 256] = std::array::from_fn(|place| place as u8);
    let mut other = 0_u8;
    for place in 0..256 {
        other = other
            .wrapping_add(state[place])
            .wrapping_add(key[place % key.len()]);
        state.swap(place, usize::from(other));
    }
    state
}

pub(crate) fn seal_blocks(key: &[u8; 16], mut bytes: Vec<u8>) -> Vec<u8> {
    let pad = 16 - bytes.len() % 16;
    bytes.resize(bytes.len() + pad, pad as u8);
    let (blocks, _) = Array::<u8, U16>::slice_as_chunks_mut(&mut bytes);
    Aes128::new(&(*key).into()).encrypt_blocks(blocks);
    bytes
}

/// `None` if it was not made with this key.
pub(crate) fn open_blocks(key: &[u8; 16], mut bytes: Vec<u8>) -> Option<Vec<u8>> {
    let (blocks, rest) = Array::<u8, U16>::slice_as_chunks_mut(&mut bytes);
    if !rest.is_empty() {
        return None;
    }
    Aes128::new(&(*key).into()).decrypt_blocks(blocks);
    let pad = *bytes.last()?;
    let end = bytes.len().checked_sub(usize::from(pad))?;
    let whole = (1..=16).contains(&pad) && bytes[end..].iter().all(|byte| *byte == pad);
    whole.then(|| {
        bytes.truncate(end);
        bytes
    })
}

/// Some programs, the service's client among them, wrote a tag for MP3 files in
/// front of MP4 files with the wrong name. The places noted inside of those are
/// not right unless the tag is left out.
fn misplaced_tag(file: &File) -> io::Result<u64> {
    let mut head = [0; 12];
    read_full(file, 0, &mut head)?;
    let Some(tag) = Id3Header::parse(&head) else {
        return Ok(0);
    };
    read_full(file, tag.end(), &mut head)?;
    Ok(if head[4..8] == *b"ftyp" { tag.end() } else { 0 })
}

/// Any audio file, open to be read from any place on: what an `.ncm` file has
/// inside, everything else as it is.
pub struct AudioFile(Inside);

enum Inside {
    Plain {
        file: File,
        /// Where the sound begins, and its length.
        start: u64,
        size: u64,
    },
    Sealed(Box<NcmFile>),
}

impl AudioFile {
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        let file = File::open(path)?;
        let mut magic = [0; MAGIC.len()];
        let read = read_full(&file, 0, &mut magic)?;
        if read == magic.len() && magic == *MAGIC {
            return Ok(Self(Inside::Sealed(Box::new(NcmFile::new(file)?))));
        }
        let length = file.metadata()?.len();
        let start = misplaced_tag(&file)?.min(length);
        Ok(Self(Inside::Plain {
            file,
            start,
            size: length - start,
        }))
    }

    /// The tag that does not belong in front of the sound, if there is one.
    pub(crate) fn misplaced_tag(&self) -> io::Result<Option<Vec<u8>>> {
        /// Longer than any with a cover.
        const LIMIT: u64 = 64 * 1024 * 1024;
        match &self.0 {
            Inside::Plain { file, start, .. } if (1..LIMIT).contains(start) => {
                let mut tag = vec![0; *start as usize];
                read_full(file, 0, &mut tag)?;
                Ok(Some(tag))
            }
            _ => Ok(None),
        }
    }

    pub fn size(&self) -> u64 {
        match &self.0 {
            Inside::Plain { size, .. } => *size,
            Inside::Sealed(ncm) => ncm.size(),
        }
    }

    /// Reads from any place on, less than asked for only at the end. Several
    /// threads can do so at once.
    pub fn read_at(&self, at: u64, buf: &mut [u8]) -> io::Result<usize> {
        match &self.0 {
            Inside::Plain { file, start, size } => {
                let Some(left) = size.checked_sub(at) else {
                    return Ok(0);
                };
                let wanted = buf.len().min(usize::try_from(left).unwrap_or(usize::MAX));
                read_full(file, start + at, &mut buf[..wanted])
            }
            Inside::Sealed(ncm) => ncm.read_at(at, buf),
        }
    }

    pub fn ncm(&self) -> Option<&NcmFile> {
        match &self.0 {
            Inside::Plain { .. } => None,
            Inside::Sealed(ncm) => Some(ncm),
        }
    }

    /// The same, for whoever reads step by step.
    pub fn reader(&self) -> AudioReader<'_> {
        AudioReader { file: self, at: 0 }
    }
}

/// All of it is there.
impl ByteSource for AudioFile {
    fn size(&self) -> u64 {
        self.size()
    }

    fn poll_read_at(
        &self,
        _: &mut Context<'_>,
        offset: u64,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        Poll::Ready(self.read_at(offset, buf))
    }
}

pub struct AudioReader<'a> {
    file: &'a AudioFile,
    at: u64,
}

impl Read for AudioReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let count = self.file.read_at(self.at, buf)?;
        self.at += count as u64;
        Ok(count)
    }
}

impl Seek for AudioReader<'_> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let place = match to {
            SeekFrom::Start(place) => Some(place),
            SeekFrom::End(by) => self.file.size().checked_add_signed(by),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
        };
        self.at = place.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.at)
    }
}

#[cfg(test)]
mod tests;
