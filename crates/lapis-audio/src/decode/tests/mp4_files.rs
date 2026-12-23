//! Builds MP4 files in code, because the ways to signal their contents only
//! differ in a few bytes.

use super::super::mp4;

/// Samples per HE-AAC packet. The AAC-LC core has half as many.
pub const PACKET: usize = 2048;
pub const RATE: u32 = 44_100;

/// How the file describes the encoder delay and padding.
#[derive(Default)]
pub struct Gaps {
    /// Duration in milliseconds and start position in the track.
    pub edits: Vec<[u32; 2]>,
    /// The iTunes tag: samples to skip and length of the recording in samples.
    pub note: Option<[u32; 2]>,
}

/// Returns the packets of a file without a container.
pub fn packets(name: &str) -> Vec<Vec<u8>> {
    const HEADER: usize = 7;
    let file = crate::testing::audio(name);
    let mut rest = &file[..];
    let mut packets = Vec::new();
    while !rest.is_empty() {
        let length = usize::from(rest[3] & 3) << 11 | usize::from(rest[4]) << 3;
        let (packet, next) = rest.split_at(length | usize::from(rest[5]) >> 5);
        packets.push(packet[HEADER..].to_vec());
        rest = next;
    }
    packets
}

fn atom(kind: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
    let body = parts.concat();
    [&words(&[body.len() as u32 + 8]), &kind[..], &body].concat()
}

fn words(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_be_bytes()).collect()
}

pub fn mp4(packets: &[Vec<u8>], config: &[u8], timescale: u32, gaps: &Gaps) -> Vec<u8> {
    let count = packets.len() as u32;
    let per_packet = PACKET as u32 * timescale / RATE;
    let all = count * per_packet;
    let part = |tag: u8, content: &[&[u8]]| {
        let content = content.concat();
        [&[tag, content.len() as u8], &content[..]].concat()
    };
    let decoder = part(4, &[&[0x40, 0x15], &[0; 11], &part(5, &[config])]);
    let esds = part(3, &[&[0; 3], &decoder, &part(6, &[&[2]])]);
    let sound = words(&[0, 1, 0, 0, 2 << 16 | 16, 0, timescale << 16]);
    let mp4a = atom(b"mp4a", &[&sound, &atom(b"esds", &[&words(&[0]), &esds])]);
    let sizes: Vec<u32> = packets.iter().map(|packet| packet.len() as u32).collect();
    let ftyp = atom(b"ftyp", &[b"M4A \0\0\0\0M4A "]);
    let stbl = atom(
        b"stbl",
        &[
            &atom(b"stsd", &[&words(&[0, 1]), &mp4a]),
            &atom(b"stts", &[&words(&[0, 1, count, per_packet])]),
            &atom(b"stsc", &[&words(&[0, 1, 1, count, 1])]),
            &atom(b"stsz", &[&words(&[0, 0, count]), &words(&sizes)]),
            &atom(b"stco", &[&words(&[0, 1, ftyp.len() as u32 + 8])]),
        ],
    );
    let mdia = atom(
        b"mdia",
        &[
            &atom(b"mdhd", &[&words(&[0, 0, 0, timescale, all, 0])]),
            &atom(b"hdlr", &[&words(&[0, 0]), b"soun", &[0; 13]]),
            &atom(b"minf", &[&atom(b"smhd", &[&words(&[0, 0])]), &stbl]),
        ],
    );
    let edits = gaps.edits.iter().flat_map(|&[length, start]| {
        // At normal speed.
        words(&[length, start, 0x10000])
    });
    let edits: Vec<u8> = edits.collect();
    let elst = atom(b"elst", &[&words(&[0, gaps.edits.len() as u32]), &edits]);
    let edts = atom(b"edts", &[&elst]);
    let udta = gaps.note.map_or(Vec::new(), |[skip, length]| {
        let padding = all - skip - length;
        let note = format!(" 00000000 {skip:08X} {padding:08X} {length:016X}");
        let item = atom(
            b"----",
            &[
                &atom(b"mean", &[&[0; 4], b"com.apple.iTunes"]),
                &atom(b"name", &[&[0; 4], b"iTunSMPB"]),
                &atom(b"data", &[&words(&[1, 0]), note.as_bytes()]),
            ],
        );
        let ilst = atom(b"ilst", &[&item]);
        atom(b"udta", &[&atom(b"meta", &[&[0; 4], &ilst])])
    });
    let matrix = words(&[0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x4000_0000]);
    let tkhd = words(&[7, 0, 0, 1, 0, all, 0, 0, 0, 0x0100_0000]);
    let tkhd = atom(b"tkhd", &[&tkhd, &matrix, &words(&[0, 0])]);
    let mvhd = words(&[0, 0, 0, 1000, all, 0x10000, 0x0100_0000, 0, 0]);
    let mvhd = atom(b"mvhd", &[&mvhd, &matrix, &words(&[0, 0, 0, 0, 0, 0, 2])]);
    let trak = atom(b"trak", &[&tkhd, &edts, &mdia]);
    let moov = atom(b"moov", &[&mvhd, &trak, &udta]);
    [ftyp, atom(b"mdat", &[&packets.concat()]), moov].concat()
}

#[test]
fn gaps_come_from_itunes_or_the_edit_list_or_the_tables() {
    // 100 packets of 1024 samples.
    let gaps = |edits: &[[u32; 2]], note| {
        let edits = edits.to_vec();
        let file = mp4(&vec![vec![0]; 100], &[], RATE / 2, &Gaps { edits, note });
        let mp4 = mp4::read(std::io::Cursor::new(file)).unwrap();
        (mp4.skip, mp4.length)
    };
    // The whole track, as closely as milliseconds can express it.
    assert_eq!(gaps(&[[4598, 1024]], None), (1024, Some(101_376)));
    // Clearly shorter than the track.
    assert_eq!(gaps(&[[1000, 1024]], None), (1024, Some(22_050)));
    // With an empty section first.
    let edits = [[50, u32::MAX], [1000, 2112]];
    assert_eq!(gaps(&edits, None), (2112, Some(22_050)));
    let note = Some([2112, 98_304]);
    assert_eq!(gaps(&[[1000, 1024]], note), (2112, Some(98_304)));
    assert_eq!(gaps(&[], None), (0, Some(102_400)));
}
