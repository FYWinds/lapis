//! Tells HE-AAC from the plain kind.
//!
//! HE-AAC is a plain stream at half the sample rate with a description of the
//! upper half of the spectrum (SBR) in every packet. symphonia leaves that out
//! without a word, and what plays then is dull. Files need not say what they
//! are: only one of three ways to mark them makes other decoders refuse.

use symphonia::core::packet::Packet;

/// How many different packets are looked at.
pub(super) const SAMPLED: usize = 16;
/// And how far to go for them, when it begins with silence: a few seconds.
pub(super) const FARTHEST: usize = 256;

/// Whether the configuration of an MP4 file says that there is SBR. `None` when
/// it says nothing.
pub(super) fn configured(config: &[u8]) -> Option<bool> {
    /// Marks an addition that older decoders pass over.
    const EXTENSION: u32 = 0x2b7;
    const SBR: u32 = 5;
    /// SBR, and stereo made of one channel.
    const PS: u32 = 29;
    const RATE_FOLLOWS: u32 = 15;

    let mut bits = Bits {
        data: config,
        at: 0,
    };
    let kind = bits.take(5)?;
    if kind == SBR || kind == PS {
        return Some(true);
    }
    if bits.take(4)? == RATE_FOLLOWS {
        bits.take(24)?;
    }
    // The channels, and three flags of the plain kind.
    bits.take(4 + 3)?;
    if bits.take(11)? != EXTENSION || bits.take(5)? != SBR {
        return None;
    }
    Some(bits.take(1)? == 1)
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_configuration_tells_in_two_ways_and_can_say_no() {
        // 44.1 kHz stereo, plain, as it is written most often.
        assert_eq!(configured(&[0x12, 0x10]), None);
        // The same with the addition that says that there is none.
        assert_eq!(configured(&[0x12, 0x10, 0x56, 0xe5, 0x00]), Some(false));
        // 22.05 kHz, first with SBR in front, then in an addition.
        assert_eq!(configured(&[0x2b, 0x92, 0x08, 0x00]), Some(true));
        assert_eq!(configured(&[0x13, 0x90, 0x56, 0xe5, 0xa0]), Some(true));
        assert_eq!(configured(&[0x12]), None);
    }
}
