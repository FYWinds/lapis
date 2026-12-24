//! Tells HE-AAC apart from AAC-LC.
//!
//! HE-AAC is an AAC-LC stream at half the sample rate, with a description of
//! the upper half of the spectrum (SBR) in every packet. symphonia silently
//! ignores SBR, so the result sounds dull. Files do not have to declare SBR,
//! and symphonia only rejects one of the three ways to signal it.

use symphonia::core::packet::Packet;

/// Number of distinct packets to check for SBR.
pub(super) const SAMPLED: usize = 16;
/// Maximum number of packets to read for that when the file starts with
/// silence: a few seconds.
pub(super) const FARTHEST: usize = 256;

/// Delay of the SBR filters, in samples at the sample rate of the AAC-LC core.
pub(super) const SBR_DELAY: u64 = 481;

/// Parameters of the AAC-LC core.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Core {
    pub sample_rate: u32,
    pub channels: u32,
}

/// The decoder configuration in an MP4 file.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Config {
    pub core: Core,
    /// Whether there is SBR. `None` if the configuration does not specify it.
    pub sbr: Option<bool>,
}

impl Config {
    /// Returns `None` if the configuration is cut off or the core is not AAC-LC.
    pub fn read(config: &[u8]) -> Option<Self> {
        /// Marks an extension that older decoders ignore.
        const EXTENSION: u32 = 0x2b7;
        const LC: u32 = 2;
        const SBR: u32 = 5;
        /// SBR with parametric stereo.
        const PS: u32 = 29;

        let mut bits = Bits {
            data: config,
            at: 0,
        };
        let mut kind = bits.take(5)?;
        let sample_rate = bits.take_rate()?;
        let channels = bits.take(4)?;
        let core = Core {
            sample_rate,
            channels,
        };
        let is_first = kind == SBR || kind == PS;
        if is_first {
            // The sample rate with SBR.
            bits.take_rate()?;
            kind = bits.take(5)?;
        }
        if kind != LC {
            return None;
        }
        let mut addition = || {
            // The extension follows three flags of the AAC-LC configuration.
            bits.take(3)?;
            (bits.take(11)? == EXTENSION && bits.take(5)? == SBR).then_some(())?;
            Some(bits.take(1)? == 1)
        };
        let sbr = if is_first { Some(true) } else { addition() };
        Some(Self { core, sbr })
    }
}

/// Whether most of the packets contain SBR. A single packet can match by
/// chance.
pub(super) fn found<'a>(packets: impl IntoIterator<Item = &'a Packet>) -> bool {
    let (mut with, mut all) = (0, 0);
    for packet in packets {
        with += usize::from(ends_with_sbr(&packet.data));
        all += 1;
    }
    all >= SAMPLED / 4 && 4 * with > 3 * all
}

/// SBR is stored in a fill element, which decoders without SBR support skip. It
/// follows the audio data, which cannot be skipped without decoding it. But a
/// fill element starts with its length. This searches for one that ends exactly
/// at the end of the packet, either directly or through further fill elements.
fn ends_with_sbr(packet: &[u8]) -> bool {
    const ID: usize = 3;
    const FILLER: u32 = 6;
    const LONGEST: usize = ID + 4 + 8 + (14 + 255) * 8;

    let bits = |at: usize, count| Bits { data: packet, at }.take(count);
    // A packet ends with three one bits, padded with zeros to a full byte.
    let Some(last) = packet.last().filter(|last| **last != 0) else {
        return false;
    };
    let Some(end) = (packet.len() * 8 - last.trailing_zeros() as usize).checked_sub(ID) else {
        return false;
    };
    if bits(end, ID) != Some(7) {
        return false;
    }
    let mut leads_to_end = vec![end];
    let mut first = end;
    for at in (0..end).rev() {
        if first - at > LONGEST {
            break;
        }
        if bits(at, ID) != Some(FILLER) {
            continue;
        }
        let mut body = at + ID + 4;
        let mut length = bits(at + ID, 4).unwrap_or(0) as usize;
        if length == 15 {
            length = 14 + bits(body, 8).unwrap_or(0) as usize;
            body += 8;
        }
        if !leads_to_end.contains(&(body + 8 * length)) {
            continue;
        }
        // SBR without or with a checksum.
        if length > 0 && matches!(bits(body, 4), Some(13 | 14)) {
            return true;
        }
        leads_to_end.push(at);
        first = at;
    }
    false
}

struct Bits<'a> {
    data: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    /// Reads up to 24 bits.
    fn take(&mut self, count: usize) -> Option<u32> {
        let end = self.at + count;
        if end > self.data.len() * 8 {
            return None;
        }
        let bytes = self.data[self.at / 8..end.div_ceil(8)].iter();
        let word = bytes.fold(0, |word, &byte| word << 8 | u32::from(byte));
        self.at = end;
        Some(word >> (end.next_multiple_of(8) - end) & ((1 << count) - 1))
    }

    fn take_rate(&mut self) -> Option<u32> {
        const RATES: [u32; 13] = [
            96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025,
            8_000, 7_350,
        ];
        const FOLLOWS: u32 = 15;
        match self.take(4)? {
            FOLLOWS => self.take(24),
            index => RATES.get(index as usize).copied(),
        }
    }
}
