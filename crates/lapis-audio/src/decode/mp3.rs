//! MP3 frames, by number.
//!
//! symphonia decodes MP3 well, but its demuxer only knows two ways to jump:
//! reading the file from the start, or guessing from the byte position and then
//! being up to a frame off, which also puts the end of the recording in the
//! wrong place. Most files have frames of one size, so the place of a frame can
//! be calculated and then checked against what is there.

use std::io::{self, BufReader, Read, Seek};

use crate::{Error, Result};

const HEADER_LEN: u64 = 4;
/// How much junk may come before the first frame.
const MAX_JUNK: u64 = 128 << 10;
/// Frames between two remembered positions.
const STRIDE: u64 = 64;
/// Frames to look at when nothing says how many there are: about a second.
const SAMPLED: u64 = 32;
/// Samples by which every decoder is late, on top of the encoder's delay.
const DECODER_DELAY: u32 = 529;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Header {
    mpeg1: bool,
    pub bitrate: u32,
    pub sample_rate: u32,
    pub channels: u16,
    /// Bytes of the whole frame.
    size: u64,
}

impl Header {
    fn parse(word: u32) -> Option<Self> {
        const MPEG1: [u32; 14] = [
            32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
        ];
        const MPEG2: [u32; 14] = [8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];

        let field = |shift: u32, mask: u32| (word >> shift & mask) as usize;
        if word >> 21 != 0x7ff || field(17, 3) != 1 {
            return None;
        }
        let (mpeg1, divisor) = match field(19, 3) {
            3 => (true, 1),
            2 => (false, 2),
            0 => (false, 4),
            _ => return None,
        };
        let rates = if mpeg1 { &MPEG1 } else { &MPEG2 };
        let bitrate = rates.get(field(12, 15).checked_sub(1)?)? * 1000;
        let sample_rate = [44_100, 48_000, 32_000].get(field(10, 3))? / divisor;
        let slots = if mpeg1 { 144 } else { 72 } * bitrate / sample_rate;
        Some(Self {
            mpeg1,
            bitrate,
            sample_rate,
            channels: if field(6, 3) == 3 { 1 } else { 2 },
            size: u64::from(slots) + field(9, 1) as u64,
        })
    }

    /// Whether both can be frames of one stream.
    fn matches(&self, other: &Self) -> bool {
        (self.mpeg1, self.sample_rate, self.channels)
            == (other.mpeg1, other.sample_rate, other.channels)
    }

    pub fn samples(&self) -> u64 {
        if self.mpeg1 { 1152 } else { 576 }
    }

    fn side_info(&self) -> usize {
        match (self.mpeg1, self.channels) {
            (true, 1) => 17,
            (true, _) => 32,
            (false, 1) => 9,
            (false, _) => 17,
        }
    }

    /// Bytes per frame when all have this one's bitrate; padding makes real
    /// frames differ by one.
    fn average_size(&self) -> f64 {
        self.samples() as f64 * f64::from(self.bitrate) / 8.0 / f64::from(self.sample_rate)
    }
}

/// What the first frame may say about the rest instead of holding sound.
#[derive(Debug, Default, PartialEq)]
struct Tag {
    frames: Option<u32>,
    bytes: Option<u32>,
    /// Samples to leave out at the start and at the end.
    gaps: Option<(u32, u32)>,
    /// Written for files whose frames differ in size.
    variable: bool,
}

impl Tag {
    fn parse(frame: &[u8], header: &Header) -> Option<Self> {
        let word = |at: usize| {
            let bytes = frame.get(at..at + 4)?;
            Some(u32::from_be_bytes(bytes.try_into().ok()?))
        };

        if frame.get(36..40) == Some(b"VBRI") {
            return Some(Self {
                bytes: word(46).filter(|&bytes| bytes > 0),
                frames: word(50).filter(|&frames| frames > 0),
                gaps: None,
                variable: true,
            });
        }

        let start = HEADER_LEN as usize + header.side_info();
        let id = frame.get(start..start + 4)?;
        if id != b"Xing" && id != b"Info" {
            return None;
        }
        let flags = word(start + 4)?;
        let mut at = start + 8;
        // Zero is what encoders leave that could not go back and fill it in.
        let mut field = |bit: u32, len: usize| {
            let present = flags & bit != 0;
            let value = present.then(|| word(at)).flatten();
            at += if present { len } else { 0 };
            value.filter(|&value| value > 0)
        };
        let frames = field(1, 4);
        let bytes = field(2, 4);
        field(4, 100);
        field(8, 4);

        let encoder = frame.get(at..at + 4);
        let gaps = frame
            .get(at + 21..at + 24)
            .filter(|_| [Some(&b"LAME"[..]), Some(b"Lavf"), Some(b"Lavc")].contains(&encoder));
        let gaps = gaps.map(|gaps| {
            let delay = u32::from(gaps[0]) << 4 | u32::from(gaps[1]) >> 4;
            let padding = u32::from(gaps[1] & 15) << 8 | u32::from(gaps[2]);
            (delay + DECODER_DELAY, padding.saturating_sub(DECODER_DELAY))
        });
        Some(Self {
            frames,
            bytes,
            gaps,
            variable: id == b"Xing",
        })
    }
}

pub(super) struct Mp3<R> {
    file: BufReader<R>,
    end: u64,
    header: Header,
    /// Position of the frame `next_frame` gives, and its number.
    at: u64,
    index: u64,
    /// Position of every `STRIDE`th frame, as far as the file was walked
    /// through from the start.
    known: Vec<u64>,
    first: u64,
    /// Nothing seen so far speaks against all frames having one bitrate.
    uniform: bool,
    frame: Vec<u8>,
    /// Samples of the encoder's lead-in.
    pub skip: u64,
    /// Samples after that which belong to the recording, if the file says so.
    pub length: Option<u64>,
    /// The same as far as it can be told from the size of the file.
    pub estimate: u64,
}

impl<R: Read + Seek> Mp3<R> {
    /// `start` is where the first frame is expected.
    pub fn open(mut file: R, start: u64, end: u64) -> Result<Self> {
        file.seek(io::SeekFrom::Start(start))?;
        let mut mp3 = Self {
            file: BufReader::with_capacity(32 << 10, file),
            end,
            header: Header {
                mpeg1: true,
                bitrate: 0,
                sample_rate: 0,
                channels: 0,
                size: 0,
            },
            at: start,
            index: 0,
            known: Vec::new(),
            first: start,
            uniform: true,
            frame: Vec::new(),
            skip: 0,
            length: None,
            estimate: 0,
        };
        let (at, header) = mp3
            .find_frame(start, start + MAX_JUNK, None)?
            .ok_or(Error::Unrecognized)?;
        mp3.header = header;
        mp3.at = at;
        mp3.first = at;

        let tag = if mp3.read_frame(at, header.size)? {
            Tag::parse(&mp3.frame, &header)
        } else {
            None
        };
        if tag.is_some() {
            mp3.at = at + header.size;
            mp3.first = mp3.at;
            if let Some(header) = mp3.header_at(mp3.at)? {
                mp3.header = header;
            }
        }
        mp3.measure(at, tag.unwrap_or_default())?;
        Ok(mp3)
    }

    /// The estimate, as long as it can be trusted.
    pub fn expected(&self) -> Option<u64> {
        self.uniform.then_some(self.estimate)
    }

    pub fn header(&self) -> &Header {
        &self.header
    }

    fn measure(&mut self, tag_at: u64, tag: Tag) -> io::Result<()> {
        self.uniform = !tag.variable;
        let samples = self.header.samples();
        let (delay, padding) = tag.gaps.unwrap_or((0, 0));
        self.skip = u64::from(delay);

        // An excerpt cut out of a longer file can still carry the tag of the
        // whole. What it says about the end is then wrong.
        let real = self.end - tag_at;
        let claimed = u64::from(tag.bytes.unwrap_or(0));
        let whole = real >= claimed - claimed / 50;
        let frames = match tag.frames.map(u64::from) {
            Some(frames) if whole => {
                let gaps = u64::from(delay) + u64::from(padding);
                self.estimate = (frames * samples).saturating_sub(gaps);
                self.length = Some(self.estimate);
                return Ok(());
            }
            Some(frames) => frames * real / claimed,
            None => ((self.end - self.first) as f64 / self.sample_size()?) as u64,
        };
        self.estimate = (frames * samples).saturating_sub(self.skip);
        Ok(())
    }

    /// Bytes per frame, going by the first ones.
    fn sample_size(&mut self) -> io::Result<f64> {
        while self.index < SAMPLED {
            let Some((at, header)) = self.settle()? else {
                break;
            };
            self.step(at, &header);
        }
        let (frames, bytes) = (self.index, self.at - self.first);
        self.index = 0;
        self.at = self.first;
        Ok(if self.uniform || frames == 0 {
            self.header.average_size()
        } else {
            bytes as f64 / frames as f64
        })
    }

    /// The next frame, or `None` at the end.
    pub fn next_frame(&mut self) -> io::Result<Option<&[u8]>> {
        let Some((at, header)) = self.settle()? else {
            return Ok(None);
        };
        if !self.read_frame(at, header.size)? {
            return Ok(None);
        }
        self.step(at, &header);
        Ok(Some(&self.frame))
    }

    /// Makes `next_frame` give frame `index`, or `None` if there are fewer.
    pub fn seek(&mut self, index: u64) -> io::Result<()> {
        let walked = self.known.len() as u64 * STRIDE;
        if index >= walked && self.uniform && self.calculate(index)? {
            return Ok(());
        }
        // From the closest place before it whose number is certain.
        let slot = (index / STRIDE).min((self.known.len() as u64).saturating_sub(1));
        if self.index > index || self.index < slot * STRIDE {
            self.index = slot * STRIDE;
            self.at = self.known.get(slot as usize).copied().unwrap_or(self.first);
        }
        while self.index < index {
            let Some((at, header)) = self.settle()? else {
                break;
            };
            self.step(at, &header);
        }
        Ok(())
    }

    /// Goes to where `index` is if all frames are alike. False if they are not.
    fn calculate(&mut self, index: u64) -> io::Result<bool> {
        let expected = self.first + (index as f64 * self.header.average_size()) as u64;
        // Rounding and the encoder's own idea of when to pad.
        for at in expected.saturating_sub(2).max(self.first)..=expected + 2 {
            if let Some(header) = self.header_at(at)?
                && header.bitrate == self.header.bitrate
                && (at + header.size >= self.end || self.header_at(at + header.size)?.is_some())
            {
                self.at = at;
                self.index = index;
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The frame at `self.at`, or the first one after it if there is junk.
    fn settle(&mut self) -> io::Result<Option<(u64, Header)>> {
        if let Some(header) = self.header_at(self.at)? {
            return Ok(Some((self.at, header)));
        }
        let like = self.header;
        self.find_frame(self.at, self.end, Some(like))
    }

    fn step(&mut self, at: u64, header: &Header) {
        self.uniform &= header.bitrate == self.header.bitrate;
        if self.index == self.known.len() as u64 * STRIDE {
            self.known.push(at);
        }
        self.index += 1;
        self.at = at + header.size;
    }

    /// The first position from `from` on with a frame that is followed by
    /// another one, or that ends the file.
    fn find_frame(
        &mut self,
        from: u64,
        to: u64,
        like: Option<Header>,
    ) -> io::Result<Option<(u64, Header)>> {
        for at in from..to.min(self.end) {
            let Some(header) = self.word_at(at)?.and_then(Header::parse) else {
                continue;
            };
            if like.is_some_and(|like| !like.matches(&header)) {
                continue;
            }
            let next = at + header.size;
            let followed = match self.word_at(next)? {
                Some(word) => Header::parse(word).is_some_and(|next| next.matches(&header)),
                None => like.is_none() && next == self.end,
            };
            if followed {
                return Ok(Some((at, header)));
            }
        }
        Ok(None)
    }

    fn header_at(&mut self, at: u64) -> io::Result<Option<Header>> {
        let header = self.word_at(at)?.and_then(Header::parse);
        Ok(header.filter(|header| header.matches(&self.header)))
    }

    fn word_at(&mut self, at: u64) -> io::Result<Option<u32>> {
        if at + HEADER_LEN > self.end {
            return Ok(None);
        }
        let mut word = [0; HEADER_LEN as usize];
        self.go_to(at)?;
        self.file.read_exact(&mut word)?;
        Ok(Some(u32::from_be_bytes(word)))
    }

    /// False if the file ends within the frame.
    fn read_frame(&mut self, at: u64, size: u64) -> io::Result<bool> {
        if at + size > self.end {
            return Ok(false);
        }
        self.go_to(at)?;
        self.frame.resize(size as usize, 0);
        self.file.read_exact(&mut self.frame)?;
        Ok(true)
    }

    fn go_to(&mut self, at: u64) -> io::Result<()> {
        // Asked and not remembered: an interrupted read leaves it anywhere.
        let now = self.file.stream_position()?;
        self.file.seek_relative(at as i64 - now as i64)
    }
}
