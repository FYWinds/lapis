//! Reads information from an MP4 file that the demuxer does not provide: the
//! codec, even if symphonia does not know it, and which part of the decoded
//! audio is the recording rather than encoder delay and padding.

use std::io::{Read, Seek, SeekFrom};

use crate::{Error, Result};

/// Far more than the tables of even the longest file need.
const MAX_MOOV: u64 = 64 << 20;
/// In units of the track, which are samples. Far longer than any real recording.
const MAX_LENGTH: u64 = 1 << 40;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Mp4 {
    /// Four-character code of the audio track's codec.
    pub codec: [u8; 4],
    /// Units per second of the fields below.
    pub timescale: u32,
    pub skip: u64,
    pub length: Option<u64>,
    /// Length of all decoded audio, including the skipped part and the padding.
    pub decoded: Option<u64>,
    /// `skip` only covers the encoder delay, not the decoder delay.
    pub skips_encoder_only: bool,
}

pub(super) fn read(mut file: impl Read + Seek) -> Result<Mp4> {
    let moov = find_moov(&mut file)?;
    let movie_timescale = child(&moov, b"mvhd").and_then(timescale);

    let (track, media) = children(&moov)
        .filter(|(kind, _)| kind == b"trak")
        .filter_map(|(_, track)| Some((track, child(track, b"mdia")?)))
        .find(|(_, media)| child(media, b"hdlr").and_then(|hdlr| hdlr.get(8..12)) == Some(b"soun"))
        .ok_or(Error::Damaged("no audio track".into()))?;

    let tables = path(media, &[b"minf", b"stbl"]);
    let codec = tables
        .and_then(|tables| child(tables, b"stsd"))
        .and_then(|stsd| children(stsd.get(8..)?).next())
        .map(|(kind, _)| kind)
        .ok_or(Error::Damaged("no sample description".into()))?;
    let timescale = child(media, b"mdhd")
        .and_then(timescale)
        .ok_or(Error::Damaged("no media header".into()))?;

    let decoded = tables
        .and_then(|tables| child(tables, b"stts"))
        .and_then(total_duration)
        // Fragmented files store their tables elsewhere.
        .filter(|&decoded| decoded > 0);
    let noted = itunes_gaps(&moov);
    let (skip, length) = noted
        .or_else(|| {
            let edits = path(track, &[b"edts", b"elst"])?;
            first_edit(edits, timescale, movie_timescale?, decoded)
        })
        // Ignore values that are invalid or belong to another track.
        .filter(|&(skip, length)| {
            skip < decoded.unwrap_or(MAX_LENGTH) && length.unwrap_or(0) < MAX_LENGTH
        })
        .unwrap_or((0, None));
    // iTunes does not include the decoder delay in `iTunSMPB`, and neither do
    // other encoders that write this tag. A few do include it, but then there is
    // not enough audio left to skip it again, which the decoder checks. Edit
    // lists mostly come from ffmpeg, which includes all delays.
    let skips_encoder_only = noted == Some((skip, length));
    Ok(Mp4 {
        codec,
        timescale,
        skip,
        length: length.or(decoded.map(|decoded| decoded.saturating_sub(skip))),
        decoded,
        skips_encoder_only,
    })
}

fn find_moov(file: &mut (impl Read + Seek)) -> Result<Vec<u8>> {
    let mut at = 0;
    loop {
        file.seek(SeekFrom::Start(at))?;
        let mut header = [0; 8];
        file.read_exact(&mut header)?;
        let mut size = u64::from(u32_at(&header, 0).unwrap_or(0));
        let mut header_len = 8;
        if size == 1 {
            let mut long = [0; 8];
            file.read_exact(&mut long)?;
            size = u64::from_be_bytes(long);
            header_len = 16;
        }
        // Zero means that the box extends to the end of the file.
        let body = size
            .checked_sub(header_len)
            .ok_or(Error::Damaged("no movie header".into()))?;
        if &header[4..] == b"moov" {
            if body > MAX_MOOV {
                return Err(Error::Damaged("movie header too large".into()));
            }
            let mut moov = vec![0; body as usize];
            file.read_exact(&mut moov)?;
            return Ok(moov);
        }
        at = at
            .checked_add(size)
            .ok_or(Error::Damaged("no movie header".into()))?;
    }
}

/// Iterates over the boxes in `data`, up to the first one that does not fit.
fn children(mut data: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    std::iter::from_fn(move || {
        let size = u32_at(data, 0)? as usize;
        let kind = data.get(4..8)?.try_into().ok()?;
        let body = data.get(8..size)?;
        data = &data[size..];
        Some((kind, body))
    })
}

fn child<'a>(data: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    children(data)
        .find(|(found, _)| found == kind)
        .map(|(_, body)| body)
}

fn path<'a>(data: &'a [u8], kinds: &[&[u8; 4]]) -> Option<&'a [u8]> {
    kinds.iter().try_fold(data, |data, kind| child(data, kind))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(data: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(data.get(at..at + 8)?.try_into().ok()?))
}

/// Reads the timescale from a movie or media header, which start the same way.
fn timescale(header: &[u8]) -> Option<u32> {
    let at = if header.first()? == &1 { 20 } else { 12 };
    u32_at(header, at).filter(|&scale| scale > 0)
}

fn total_duration(stts: &[u8]) -> Option<u64> {
    let (entries, _) = stts.get(8..)?.as_chunks::<8>();
    entries.iter().try_fold(0u64, |total, entry| {
        let packets = u64::from(u32_at(entry, 0)?);
        total.checked_add(packets * u64::from(u32_at(entry, 4)?))
    })
}

/// Reads the gap information that iTunes writes, in samples. It is exact, so it
/// takes priority over the edit list.
fn itunes_gaps(moov: &[u8]) -> Option<(u64, Option<u64>)> {
    let meta = path(moov, &[b"udta", b"meta"])?;
    let items = child(meta.get(4..)?, b"ilst")?;
    let note = children(items)
        .filter(|(kind, _)| kind == b"----")
        .find(|(_, item)| child(item, b"name").and_then(|name| name.get(4..)) == Some(b"iTunSMPB"))
        .and_then(|(_, item)| child(item, b"data")?.get(8..))?;
    let mut fields = std::str::from_utf8(note)
        .ok()?
        .split_ascii_whitespace()
        .skip(1);
    let delay = u64::from_str_radix(fields.next()?, 16).ok()?;
    let _padding = fields.next()?;
    let length = u64::from_str_radix(fields.next()?, 16).ok()?;
    (length > 0).then_some((delay, Some(length)))
}

/// Returns the part of the track that the edit list selects. Music files do not
/// have more than one such part, so only the first one is used.
fn first_edit(
    elst: &[u8],
    timescale: u32,
    movie_timescale: u32,
    decoded: Option<u64>,
) -> Option<(u64, Option<u64>)> {
    let long = elst.first()? == &1;
    let entries = elst.get(8..)?.chunks_exact(if long { 20 } else { 12 });
    let (duration, start) = entries
        .filter_map(|entry| {
            Some(if long {
                (u64_at(entry, 0)?, u64_at(entry, 8)? as i64)
            } else {
                (
                    u64::from(u32_at(entry, 0)?),
                    i64::from(u32_at(entry, 4)? as i32),
                )
            })
        })
        // A negative start marks an empty section before the audio.
        .find(|&(_, start)| start >= 0)?;
    let skip = start as u64;
    if duration == 0 {
        return Some((skip, None));
    }

    let scale = |ticks: u64| {
        (u128::from(ticks) * u128::from(timescale)).div_ceil(u128::from(movie_timescale)) as u64
    };
    let length = scale(duration);
    // The movie timescale is often in milliseconds, which is too coarse for an
    // exact cut. If the edit ends within one such unit of the end of the track,
    // use the end of the track.
    let rest = decoded.map(|decoded| decoded.saturating_sub(skip));
    Some((
        skip,
        match rest {
            Some(rest) if rest.abs_diff(length) <= scale(1) => Some(rest),
            _ => Some(length),
        },
    ))
}
