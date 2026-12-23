//! `he-sweep.aac` and `he-v2-sweep.aac` have a sweep and noise in both channels,
//! the right one half as loud. The MP4 files around them are made here, as the
//! ways to say what is in them differ in a few bytes.

use super::{
    gaps::{atom, noted, words},
    *,
};
use crate::{Measured, measure, testing::rms};

const RATE: u32 = 44_100;
/// Samples in a packet.
const PACKET: usize = 2048;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Marked {
    Not,
    /// In an addition that older decoders pass over.
    Behind,
    /// They refuse this one.
    InFront,
}

/// The packets of a file without a container.
fn packets(name: &str) -> Vec<Vec<u8>> {
    const HEADER: usize = 7;
    let file = audio(name);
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

fn config(name: &str, marked: Marked) -> &'static [u8] {
    let is_v2 = name.starts_with("he-v2");
    match (marked, is_v2) {
        (Marked::Not, false) => &[0x13, 0x90],
        (Marked::Not, true) => &[0x13, 0x88],
        (Marked::Behind, false) => &[0x13, 0x90, 0x56, 0xe5, 0xa0],
        (Marked::Behind, true) => &[0x13, 0x88, 0x56, 0xe5, 0xa5, 0x48, 0x80],
        (Marked::InFront, false) => &[0x2b, 0x92, 0x08, 0x00],
        (Marked::InFront, true) => &[0xeb, 0x8a, 0x08, 0x00],
    }
}

/// What the encoder has added, in units of the track.
#[derive(Clone, Copy)]
enum Gaps {
    Unknown,
    Edit { skip: u32, length: u32 },
    Note { skip: u32, length: u32 },
}

fn mp4(packets: &[Vec<u8>], config: &[u8], timescale: u32, gaps: Gaps) -> Vec<u8> {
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
    let (mut edits, mut tags) = (Vec::new(), Vec::new());
    match gaps {
        Gaps::Unknown => {}
        Gaps::Edit { skip, length } => {
            let elst = atom(b"elst", &[&words(&[0, 1, length, skip, 0x10000])]);
            edits = atom(b"edts", &[&elst]);
        }
        Gaps::Note { skip, length } => {
            let padding = all - skip - length;
            tags = noted(&format!(" 00000000 {skip:08X} {padding:08X} {length:016X}"));
        }
    }
    let matrix = words(&[0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x4000_0000]);
    let tkhd = words(&[7, 0, 0, 1, 0, all, 0, 0, 0, 0x0100_0000]);
    let tkhd = atom(b"tkhd", &[&tkhd, &matrix, &words(&[0, 0])]);
    let mvhd = words(&[0, 0, 0, timescale, all, 0x10000, 0x0100_0000, 0, 0]);
    let mvhd = atom(b"mvhd", &[&mvhd, &matrix, &words(&[0, 0, 0, 0, 0, 0, 2])]);
    let moov = atom(
        b"moov",
        &[&mvhd, &atom(b"trak", &[&tkhd, &edits, &mdia]), &tags],
    );
    [ftyp, atom(b"mdat", &[&packets.concat()]), moov].concat()
}

/// The strength of all that sounds from 12 to 16 kHz, in dB.
fn highs(samples: &[f64]) -> f64 {
    const SIZE: usize = 1024;
    let bin = |block: &[f64; SIZE], bin: usize| {
        let step = TAU * bin as f64 / SIZE as f64;
        let (mut re, mut im) = (0.0, 0.0);
        for (n, sample) in block.iter().enumerate() {
            let window = 1.0 - (TAU * n as f64 / SIZE as f64).cos();
            let (sin, cos) = (step * n as f64).sin_cos();
            re += sample * window * cos;
            im += sample * window * sin;
        }
        (re * re + im * im) / (SIZE * SIZE) as f64
    };
    let bins = |hertz: usize| hertz * SIZE / RATE as usize;
    let (blocks, _) = samples.as_chunks::<SIZE>();
    let blocks: Vec<_> = blocks.iter().step_by(8).collect();
    let each = blocks
        .iter()
        .flat_map(|block| (bins(12_000)..bins(16_000)).map(|at| bin(block, at)));
    10.0 * (each.sum::<f64>() / blocks.len() as f64).log10()
}

/// How much two recordings of the same differ, in dB below the first one. Only
/// below the upper half of the spectrum: there the noise is made up, and that is
/// not the same everywhere after a jump.
fn difference(a: &[f64], b: &[f64]) -> f64 {
    let smooth = |samples: &[f64]| -> Vec<f64> {
        let means = |samples: &[f64]| samples.windows(16).map(|part| part.iter().sum()).collect();
        let once: Vec<f64> = means(samples);
        means(&once)
    };
    let (a, b) = (smooth(a), smooth(b));
    let rest: Vec<f64> = a.iter().zip(&b).map(|(a, b)| a - b).collect();
    db(rms(&a) / rms(&rest))
}

#[test]
fn all_of_it_plays_however_it_is_marked() {
    for name in ["he-sweep.aac", "he-v2-sweep.aac"] {
        let (format, bare) = decode(name);
        let packets = packets(name);
        assert_eq!((format.codec, format.channels), (Codec::Aac, 2), "{name}");
        assert_eq!(format.sample_rate, RATE, "{name}");
        assert_eq!(bare.len() / 2, packets.len() * PACKET, "{name}");
        let claimed = format.duration.unwrap().as_secs_f64();
        let real = bare.len() as f64 / 2.0 / f64::from(RATE);
        assert!(
            (claimed - real).abs() < 0.3,
            "{name}: {claimed} s, {real} s"
        );

        let inside = 2 * 10_000..2 * 160_000;
        let (left, right) = (left(&bare[inside.clone()]), right(&bare[inside]));
        let loudness = (highs(&left), highs(&right));
        let balance = db(rms(&left) / rms(&right));
        println!("{name}: {loudness:.1?} dB above 12 kHz, {balance:.1} dB to the left");
        // 6 dB apart when it was encoded.
        assert!((loudness.0 + 33.1).abs() < 5.0, "{name}: {loudness:?}");
        assert!((loudness.1 + 39.1).abs() < 5.0, "{name}: {loudness:?}");
        assert!((balance - 6.0).abs() < 0.5, "{name}: {balance}");

        for marked in [Marked::Not, Marked::Behind, Marked::InFront] {
            // Tracks count the samples of the plain stream, or all of them.
            for timescale in [RATE / 2, RATE] {
                let file = mp4(&packets, config(name, marked), timescale, Gaps::Unknown);
                let mut decoder = open(file).unwrap();
                let what = format!("{name}, marked {marked:?}, {timescale}");
                assert_eq!(decoder.format().sample_rate, RATE, "{what}");
                let length = duration(bare.len() as u64 / 2, RATE);
                assert_eq!(decoder.format().duration, Some(length), "{what}");
                assert!(read_all(&mut decoder) == bare, "{what}");
            }
        }
    }
}

/// 1.5 seconds of the tone, from the beginning of a wave.
#[test]
fn nothing_but_the_recording_plays() {
    const LENGTH: u32 = 3 * RATE / 4;
    let packets = packets("he.aac");
    // The encoder is 2048 samples of the plain stream late, and what the decoder
    // adds is not mentioned in the note, but is in the edit list.
    let gaps = [
        Gaps::Note {
            skip: 2048,
            length: LENGTH,
        },
        Gaps::Edit {
            skip: 2048 + 481,
            length: LENGTH,
        },
    ];
    for gaps in gaps {
        let config = config("he.aac", Marked::Not);
        let mut decoder = open(mp4(&packets, config, RATE / 2, gaps)).unwrap();
        let samples = read_all(&mut decoder);
        assert_eq!(samples.len() / 2, 2 * LENGTH as usize);
        let tone = fit(&left(&samples)[2205..][..44_100], TONE, RATE);
        let late = (0.5 * TAU - tone.phase).rem_euclid(TAU) - 0.5 * TAU;
        let late = late / (TAU * TONE / f64::from(RATE));
        // The encoder is not that exact itself.
        assert!(late.abs() < 2.0, "late by {late}");
        assert!((tone.amplitude - 0.5).abs() < 0.01, "{tone:?}");
        let start = rms(&left(&samples)[..441]);
        assert!(start > 0.2, "begins with silence: {start}");
    }
    // One that has counted it: there would be too little sound after it.
    let whole = packets.len() as u32 * PACKET as u32 / 2;
    let gaps = Gaps::Note {
        skip: 2048 + 481,
        length: whole - 2048 - 481 - 100,
    };
    let config = config("he.aac", Marked::InFront);
    let mut decoder = open(mp4(&packets, config, RATE / 2, gaps)).unwrap();
    let (_, bare) = decode("he.aac");
    let samples = read_all(&mut decoder);
    assert!(samples == bare[2 * 2 * (2048 + 481)..][..samples.len()]);
}

#[test]
fn a_seek_leads_to_the_place() {
    for name in ["he-sweep.aac", "he-v2-sweep.aac"] {
        let contained = mp4(
            &packets(name),
            config(name, Marked::Behind),
            RATE / 2,
            Gaps::Unknown,
        );
        let (_, all) = decode(name);
        let frames = all.len() / 2;
        for file in [audio(name), contained] {
            let mut decoder = open(file).unwrap();
            for place in [
                frames / 2,
                100,
                frames - 5000,
                frames / 3,
                0,
                1,
                frames / 3 + 1,
            ] {
                decoder.seek(place as u64).unwrap();
                assert_eq!(decoder.position(), place as u64);
                let rest = read_all(&mut decoder);
                assert_eq!(rest.len() / 2, frames - place, "{name} from {place}");
                if place < 1000 {
                    // Hardly anything but the lead-in, which is silent.
                    continue;
                }
                let part = 2 * place..2 * (place + 4000).min(frames);
                for side in [left, right] {
                    let (all, rest) = (side(&all[part.clone()]), side(&rest[..part.len()]));
                    let below = difference(&all, &rest);
                    assert!(below > 40.0, "{name} from {place}: {below} dB");
                    // It does not take a while until that half is there.
                    let more = highs(&rest) - highs(&all);
                    assert!(more.abs() < 3.0, "{name} from {place}: {more} dB");
                }
            }
            decoder.seek(frames as u64 + 1000).unwrap();
            assert!(read_all(&mut decoder).is_empty());
        }
    }
}

#[test]
fn damage_is_silent_or_an_error() {
    for name in ["he-sweep.aac", "he-v2-sweep.aac"] {
        let whole = packets(name);
        let config = config(name, Marked::InFront);
        let contain = |packets: &[Vec<u8>]| mp4(packets, config, RATE / 2, Gaps::Unknown);
        let (_, good) = decode(name);
        let last = whole.len() - 1;
        for damaged in [20..21, 30..40, 0..1, last..last + 1] {
            let mut packets = whole.clone();
            for packet in &mut packets[damaged.clone()] {
                packet.fill(0x55);
            }
            let samples = read_all(&mut open(contain(&packets)).unwrap());
            assert_eq!(samples.len(), good.len(), "{name}, {damaged:?}");
            // As soon as the decoder is told again how to read the upper half.
            let after = 2 * PACKET * (damaged.end + 25);
            if after < good.len() {
                let (a, b) = (left(&good[after..]), left(&samples[after..]));
                assert!(difference(&a, &b) > 40.0, "{name}, {damaged:?}");
            }
        }

        let mut packets = [&whole[..], &whole].concat();
        for packet in &mut packets[10..] {
            packet.fill(0x55);
        }
        let mut decoder = open(contain(&packets)).unwrap();
        let mut samples = Vec::new();
        let error = loop {
            match decoder.read(&mut samples) {
                Ok(true) => {}
                Ok(false) => panic!("{name}: garbage was played"),
                Err(error) => break error,
            }
        };
        assert!(matches!(error, Error::Damaged(_)), "{name}: {error:?}");
    }
}

#[test]
fn its_loudness_can_be_told() {
    let measured = measure(Memory::complete(audio("he.aac")), Part::default(), || true);
    let Ok(Measured::Sound(loudness)) = measured else {
        panic!("{measured:?}");
    };
    assert!((loudness.integrated + 8.1).abs() < 0.5, "{loudness:?}");
}
