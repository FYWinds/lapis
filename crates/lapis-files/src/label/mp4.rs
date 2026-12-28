//! Adds tags to an MP4 file without touching the ones it has.
//!
//! The file is a tree of atoms. The tags are in `moov/udta/meta/ilst`. `moov` also
//! has the offsets of the audio in the file, which change if `moov` comes first.

use std::{
    collections::HashSet,
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    ops::Range,
};

use super::{Error, Gaps};
use crate::{
    extra::{Extra, name_of, named},
    ncm::read_full,
};

/// No valid `moov` is longer than this.
const LIMIT: u64 = 256 * 1024 * 1024;
const ILST: [[u8; 4]; 3] = [*b"udta", *b"meta", *b"ilst"];

/// An atom within the bytes of its parent.
#[derive(Clone)]
struct Atom {
    kind: [u8; 4],
    start: usize,
    /// The part after the header.
    body: Range<usize>,
}

/// Returns the atoms in a part of `moov`. Stops at the first one that is invalid:
/// `udta` can end with four zeros.
fn atoms(data: &[u8], within: Range<usize>) -> Vec<Atom> {
    let mut found = Vec::new();
    let mut at = within.start;
    while let Some((&[a, b, c, d, k0, k1, k2, k3], _)) = data[at..within.end].split_first_chunk() {
        let size = u32::from_be_bytes([a, b, c, d]) as usize;
        if size < 8 || size > within.end - at {
            break;
        }
        found.push(Atom {
            kind: [k0, k1, k2, k3],
            start: at,
            body: at + 8..at + size,
        });
        at += size;
    }
    found
}

/// The part of an atom with its children.
fn content(data: &[u8], parent: &Atom) -> Range<usize> {
    let mut body = parent.body.clone();
    // Most programs write a version before the children of `meta`.
    if parent.kind == *b"meta" && data.get(body.start + 4..body.start + 8) != Some(b"hdlr") {
        body.start = body.end.min(body.start + 4);
    }
    body
}

fn children(data: &[u8], parent: &Atom) -> Vec<Atom> {
    atoms(data, content(data, parent))
}

struct Moov {
    /// Where it is in the file, with its header.
    place: Range<u64>,
    data: Vec<u8>,
    /// The bodies of the atoms with the audio.
    sound: Vec<Range<u64>>,
    /// Whether the file has fragments, which have offsets of their own.
    is_fragmented: bool,
}

impl Moov {
    fn read(file: &File) -> Result<Self, Error> {
        let length = file.metadata()?.len();
        let (mut moov, mut sound, mut is_fragmented) = (None, Vec::new(), false);
        let mut at = 0;
        while at < length {
            let mut head = [0; 16];
            let count = read_full(file, at, &mut head)?;
            let [a, b, c, d, kind @ .., _, _, _, _, _, _, _, _] = head;
            let (size, start) = match u32::from_be_bytes([a, b, c, d]) {
                0 => (length - at, 8),
                1 => (u64::from_be_bytes(*head.last_chunk().expect("8 bytes")), 16),
                size => (size.into(), 8),
            };
            if count < 8 || size < start || size > length - at {
                return Err("an atom exceeds the file".into());
            }
            let end = at + size;
            match &kind {
                b"moov" if start == 8 && size <= LIMIT => moov = Some(at..end),
                b"mdat" => sound.push(at + start..end),
                b"moof" => is_fragmented = true,
                _ => {}
            }
            at = end;
        }
        let place = moov.ok_or("the file has no usable index")?;
        let mut data = vec![0; (place.end - place.start) as usize];
        read_full(file, place.start, &mut data)?;
        Ok(Self {
            place,
            data,
            sound,
            is_fragmented,
        })
    }

    fn root(&self) -> Atom {
        Atom {
            kind: *b"moov",
            start: 0,
            body: 8..self.data.len(),
        }
    }

    /// Returns `moov` and the atoms on the way to the tags, as far as they exist.
    fn way(&self) -> Result<Vec<Atom>, Error> {
        let mut way = vec![self.root()];
        for (depth, kind) in ILST.iter().enumerate() {
            let all = children(&self.data, &way[depth]);
            if kind == b"ilst"
                && let Some(handler) = all.iter().find(|atom| atom.kind == *b"hdlr")
                && self.data[handler.body.clone()].get(8..12) != Some(b"mdir")
            {
                return Err("the file has another kind of tags".into());
            }
            match all.into_iter().find(|atom| atom.kind == *kind) {
                Some(atom) => way.push(atom),
                None => break,
            }
        }
        Ok(way)
    }

    fn extras(&self) -> Result<HashSet<Extra>, Error> {
        let way = self.way()?;
        let Some(list) = way.get(ILST.len()) else {
            return Ok(HashSet::new());
        };
        let tags = children(&self.data, list);
        let extras = tags.iter().filter_map(|tag| match &tag.kind {
            b"aART" => Some(Extra::AlbumArtist),
            b"\xA9day" => Some(Extra::Date),
            b"disk" => Some(Extra::Disc),
            b"\xA9lyr" => Some(Extra::Lyrics),
            b"\xA9wrt" => Some(Extra::Composer),
            b"----" => {
                let parts = children(&self.data, tag);
                let name = parts.iter().find(|part| part.kind == *b"name")?;
                named(str::from_utf8(self.data[name.body.clone()].get(4..)?).ok()?)
            }
            _ => None,
        });
        Ok(extras.collect())
    }

    /// The places in `data` of the offsets of the audio, and their lengths.
    fn offsets(&self) -> Vec<Range<usize>> {
        let mut tables = vec![self.root()];
        for kind in [b"trak", b"mdia", b"minf", b"stbl"] {
            let all = tables
                .iter()
                .flat_map(|parent| children(&self.data, parent));
            tables = all.filter(|atom| atom.kind == *kind).collect();
        }
        let mut offsets = Vec::new();
        for table in tables.iter().flat_map(|table| children(&self.data, table)) {
            let length = match &table.kind {
                b"stco" => 4,
                b"co64" => 8,
                _ => continue,
            };
            // The version and the number of offsets come first.
            let first = table.body.end.min(table.body.start + 8);
            let count = self.offset(&(first.saturating_sub(4)..first)) as usize;
            let all = (first..table.body.end + 1 - length).step_by(length);
            offsets.extend(all.take(count).map(|at| at..at + length));
        }
        offsets
    }

    fn offset(&self, place: &Range<usize>) -> u64 {
        let bytes = self.data[place.clone()].iter();
        bytes.fold(0, |offset, byte| offset << 8 | u64::from(*byte))
    }

    /// Inserts bytes at the end of the last of these atoms, each of which is
    /// inside the one before it.
    fn insert(&mut self, way: &[Atom], new: &[u8]) -> Result<(), Error> {
        let last = way.last().expect("the way begins with the root");
        let all = children(&self.data, last);
        let end = match all.last() {
            Some(child) => child.body.end,
            None => content(&self.data, last).start,
        };
        self.data.splice(end..end, new.iter().copied());
        for atom in way {
            let size = u32::try_from(atom.body.end - atom.start + new.len())?;
            self.data[atom.start..atom.start + 4].copy_from_slice(&size.to_be_bytes());
        }
        Ok(())
    }
}

fn atom(kind: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
    let size = 8 + parts.iter().map(|part| part.len()).sum::<usize>();
    let mut atom = Vec::with_capacity(size);
    atom.extend((size as u32).to_be_bytes());
    atom.extend(kind);
    parts.iter().for_each(|part| atom.extend(*part));
    atom
}

fn tag(extra: Extra, text: &str) -> Result<Vec<u8>, Error> {
    // Type 1 is UTF-8. The language is not specified.
    let data = atom(b"data", &[&[0, 0, 0, 1, 0, 0, 0, 0], text.as_bytes()]);
    let kind = match extra {
        Extra::AlbumArtist => b"aART",
        Extra::Date => b"\xA9day",
        Extra::Lyrics => b"\xA9lyr",
        Extra::Composer => b"\xA9wrt",
        Extra::Disc => {
            let [high, low] = text.parse::<u16>()?.to_be_bytes();
            // The number of discs is unknown.
            let data = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, high, low, 0, 0];
            return Ok(atom(b"disk", &[&atom(b"data", &[&data])]));
        }
        Extra::Gain | Extra::Peak | Extra::Lyricist | Extra::Arranger => {
            let mean = atom(b"mean", &[&[0; 4], b"com.apple.iTunes"]);
            let name = atom(b"name", &[&[0; 4], name_of(extra).as_bytes()]);
            return Ok(atom(b"----", &[&mean, &name, &data]));
        }
    };
    Ok(atom(kind, &[&data]))
}

pub fn extras_of(file: &File) -> Result<HashSet<Extra>, Error> {
    Moov::read(file)?.extras()
}

/// Adds tags to a file in place. If this fails, the file may be damaged.
pub fn fill(mut file: &File, gaps: &Gaps) -> Result<(), Error> {
    let mut new = Vec::new();
    for (extra, text) in gaps {
        new.extend(tag(*extra, text)?);
    }
    if new.is_empty() {
        return Ok(());
    }
    let mut moov = Moov::read(file)?;
    let end = moov.place.end;
    let is_last = end == file.metadata()?.len();
    if moov.is_fragmented && !is_last {
        return Err("tags cannot be added to a fragmented file".into());
    }

    // Create the atoms that do not exist yet, from the innermost one.
    let way = moov.way()?;
    for kind in ILST[way.len() - 1..].iter().rev() {
        new = match kind {
            b"meta" => {
                let mut handler = [0; 25];
                handler[8..16].copy_from_slice(b"mdirappl");
                atom(kind, &[&[0; 4], &atom(b"hdlr", &[&handler]), &new])
            }
            _ => atom(kind, &[&new]),
        };
    }
    // The size is unchanged up to here, so the offsets are where they were.
    if !is_last {
        let places = moov.offsets();
        let offsets: Vec<u64> = places.iter().map(|place| moov.offset(place)).collect();
        let is_known = |sound: &&Range<u64>| offsets.iter().any(|at| sound.contains(at));
        let mut moved = moov.sound.iter().filter(|sound| sound.start >= end);
        if !moved.all(|sound| is_known(&sound)) {
            return Err("the offsets of the audio were not found".into());
        }
        for place in places {
            let offset = moov.offset(&place);
            if offset >= end {
                let offset = (offset + new.len() as u64).to_be_bytes();
                let (unused, offset) = offset.split_at(8 - place.len());
                if unused.iter().any(|byte| *byte != 0) {
                    return Err("the file is too large".into());
                }
                moov.data[place].copy_from_slice(offset);
            }
        }
    }
    moov.insert(&way, &new)?;

    let mut rest = Vec::new();
    file.seek(SeekFrom::Start(end))?;
    file.read_to_end(&mut rest)?;
    file.seek(SeekFrom::Start(moov.place.start))?;
    file.write_all(&moov.data)?;
    file.write_all(&rest)?;
    Ok(())
}

/// Besides the audio itself, returns the start of each piece of it, so that wrong
/// offsets are noticed.
pub fn sound_of(file: &File) -> Result<Vec<Range<u64>>, Error> {
    const START: u64 = 8;
    let length = file.metadata()?.len();
    let moov = Moov::read(file)?;
    let pieces = moov.offsets();
    let pieces = pieces.iter().map(|place| {
        let start = moov.offset(place).min(length);
        start..length.min(start + START)
    });
    Ok(moov.sound.iter().cloned().chain(pieces).collect())
}

/// The tags as bytes.
#[cfg(test)]
pub fn raw_tags(file: &File) -> Vec<Vec<u8>> {
    let moov = Moov::read(file).unwrap();
    let way = moov.way().unwrap();
    let tags = children(&moov.data, &way[ILST.len()]);
    let raw = |tag: &Atom| moov.data[tag.start..tag.body.end].to_vec();
    tags.iter().map(raw).collect()
}
