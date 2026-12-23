//! Tells HE-AAC from the plain kind.
//!
//! HE-AAC is a plain stream at half the sample rate with a description of the
//! upper half of the spectrum (SBR) in every packet. symphonia leaves that out
//! without a word, and what plays then is dull. Files need not say what they
//! are: only one of three ways to mark them makes it refuse.

use symphonia::core::packet::Packet;

/// How many different packets are looked at.
pub(super) const SAMPLED: usize = 16;
/// And how far to go for them, when it begins with silence: a few seconds.
pub(super) const FARTHEST: usize = 256;

/// How much later the sound comes out of the filters of SBR, in samples of the
/// plain stream.
pub(super) const SBR_DELAY: u64 = 481;

/// The plain stream inside.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Core {
    pub sample_rate: u32,
    pub channels: u32,
}

/// The configuration in an MP4 file.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Config {
    pub core: Core,
    /// Whether there is SBR. `None` when it says nothing.
    pub sbr: Option<bool>,
}

impl Config {
    /// `None` for one that is cut off, or of a stream that is not plain inside.
    pub fn read(config: &[u8]) -> Option<Self> {
        /// Marks an addition that older decoders pass over.
        const EXTENSION: u32 = 0x2b7;
        const LC: u32 = 2;
        const SBR: u32 = 5;
        /// SBR, and stereo made of one channel.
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
            // The rate it comes to with SBR.
            bits.take_rate()?;
            kind = bits.take(5)?;
        }
        if kind != LC {
            return None;
        }
        let mut addition = || {
            // Three flags of the plain kind come before it.
            bits.take(3)?;
            (bits.take(11)? == EXTENSION && bits.take(5)? == SBR).then_some(())?;
            Some(bits.take(1)? == 1)
        };
        let sbr = if is_first { Some(true) } else { addition() };
        Some(Self { core, sbr })
    }
}

/// Whether most of the packets have SBR in them. In a single one the same bits
/// can come about by chance.
pub(super) fn found<'a>(packets: impl IntoIterator<Item = &'a Packet>) -> bool {
    let (mut with, mut all) = (0, 0);
    for packet in packets {
        with += usize::from(ends_with_sbr(&packet.data));
        all += 1;
    }
    all >= SAMPLED / 4 && 4 * with > 3 * all
}

/// SBR is a filler, for decoders that do not know it. It comes after the sound,
/// which cannot be stepped over without decoding it. But a filler has its length
/// in front: one that leads, over more of them if there are any, exactly to the
/// end of the packet is one.
fn ends_with_sbr(packet: &[u8]) -> bool {
    const ID: usize = 3;
    const FILLER: u32 = 6;
    const LONGEST: usize = ID + 4 + 8 + (14 + 255) * 8;

    let bits = |at: usize, count| Bits { data: packet, at }.take(count);
    // Three ones are the end, and zeros fill up the last byte.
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
        // With or without a checksum.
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
    /// Up to 24 of them.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_configuration_tells_in_two_ways_and_can_say_no() {
        let read = |config: &[u8]| {
            let config = Config::read(config)?;
            Some((config.core.sample_rate, config.core.channels, config.sbr))
        };
        // 44.1 kHz stereo, plain, as it is written most often.
        assert_eq!(read(&[0x12, 0x10]), Some((44_100, 2, None)));
        // The same with the addition that says that there is none.
        let plain = [0x12, 0x10, 0x56, 0xe5, 0x00];
        assert_eq!(read(&plain), Some((44_100, 2, Some(false))));
        // 22.05 kHz, first with SBR in front, then in an addition.
        let half = Some((22_050, 2, Some(true)));
        assert_eq!(read(&[0x2b, 0x92, 0x08, 0x00]), half);
        assert_eq!(read(&[0x13, 0x90, 0x56, 0xe5, 0xa0]), half);
        // With parametric stereo, which is one channel inside.
        let one = Some((22_050, 1, Some(true)));
        assert_eq!(read(&[0xeb, 0x8a, 0x08, 0x00]), one);
        // The rate in full.
        assert_eq!(
            read(&[0x17, 0x80, 0x2b, 0x11, 0x10]),
            Some((22_050, 2, None))
        );
        assert_eq!(read(&[0x12]), None);
        // Something else inside.
        assert_eq!(read(&[0x0a, 0x10]), None);
    }
}
