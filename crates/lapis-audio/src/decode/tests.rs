use std::{f64::consts::TAU, sync::Arc};

use super::*;
use crate::{
    source::Interrupt,
    testing::{CUT, Memory, TONE, audio, fit, left, right, tone, wav},
};

mod he_aac;
mod mp4_files;

fn open(file: Vec<u8>) -> Result<Decoder> {
    let source = Memory::complete(file);
    Decoder::open(SourceReader::new(source, Arc::new(Interrupt::default())))
}

fn read_all(decoder: &mut Decoder) -> Vec<f32> {
    let mut samples = Vec::new();
    while decoder.read(&mut samples).unwrap() {}
    samples
}

fn decode(name: &str) -> (Format, Vec<f32>) {
    let mut decoder = open(audio(name)).unwrap();
    let samples = read_all(&mut decoder);
    (decoder.format().clone(), samples)
}

/// The delay and padding that encoders add must not be in the output.
#[test]
fn every_format_gives_back_exactly_what_was_encoded() {
    for (name, codec) in [
        ("first.mp3", Codec::Mp3),
        ("first.m4a", Codec::Aac),
        ("first.flac", Codec::Flac),
        ("first-alac.m4a", Codec::Alac),
        ("first.ogg", Codec::Vorbis),
    ] {
        let (format, samples) = decode(name);
        assert_eq!(format.codec, codec, "{name}");
        assert_eq!(samples.len() / 2, CUT, "{name}");
        assert_eq!(format.duration, Some(duration(CUT as u64, 44_100)));
        // A wrong start shows up as a wrong phase. The edges are excluded,
        // because codecs cannot reproduce a hard edge well.
        let edge = 1200;
        let phase = fit(&left(&samples)[edge..CUT - edge], TONE, 44_100).phase;
        let step = TAU * TONE / 44_100.0;
        let late = (step * edge as f64 - phase + 0.5 * TAU).rem_euclid(TAU) - 0.5 * TAU;
        assert!((late / step).abs() < 0.01, "{name}: late by {late}");
    }
}

#[test]
fn a_seek_leads_to_the_exact_sample() {
    for name in [
        "sweep-cbr.mp3",
        "sweep-bare.mp3",
        "sweep-vbr.mp3",
        "sweep.m4a",
        "sweep.aac",
        "sweep.ogg",
        "sweep.flac",
    ] {
        let (_, all) = decode(name);
        let mut decoder = open(audio(name)).unwrap();
        let frames = all.len() / 2;
        for place in [frames / 2, frames - 50, 0, frames / 3 + 1] {
            decoder.seek(place as u64).unwrap();
            let rest = read_all(&mut decoder);
            assert_eq!(rest.len() / 2, frames - place, "{name} from {place}");
            let off = rest.iter().zip(&all[2 * place..]).map(|(a, b)| a - b);
            let worst = off.fold(0.0, |worst: f32, off| worst.max(off.abs()));
            assert!(worst < 1e-6, "{name} from {place}: off by {worst}");
        }
    }
}

/// Otherwise all of it would have to be downloaded first.
#[test]
fn a_seek_does_not_read_everything_before() {
    let file = audio("sweep-bare.mp3").repeat(4);
    let size = file.len() as u64;
    let source = Memory::complete(file);
    let reader = SourceReader::new(source.clone(), Arc::new(Interrupt::default()));
    let mut decoder = Decoder::open(reader).unwrap();
    source.given();
    decoder.seek(20 * 44_100).unwrap();
    decoder.read(&mut Vec::new()).unwrap();
    let given = source.given();
    assert!(given < size / 2, "{given} of {size}");
}

#[test]
fn tags_before_the_sound_are_skipped() {
    let mut file = b"ID3\x04\0\0\0\0\x08\0".to_vec();
    file.extend([0; 1024]);
    file.extend(audio("first.flac"));
    assert_eq!(read_all(&mut open(file).unwrap()), decode("first.flac").1);
}

#[test]
fn an_excerpt_with_the_tag_of_the_whole_file_plays_to_its_end() {
    let mut file = audio("sweep-cbr.mp3");
    file.truncate(file.len() / 2);
    let mut decoder = open(file).unwrap();
    let claimed = decoder.format().duration.unwrap().as_secs_f64();
    let real = read_all(&mut decoder).len() as f64 / 2.0 / 44_100.0;
    assert!((claimed - real).abs() < 0.06, "{claimed} s, {real} s");
}

#[test]
fn a_tag_that_was_never_filled_in_counts_as_none() {
    let mut file = audio("sweep-vbr.mp3");
    let whole = read_all(&mut open(file.clone()).unwrap());
    let tag = file.windows(4).position(|four| four == b"Xing").unwrap();
    // The frame and byte counts, which follow the flags.
    file[tag + 8..tag + 16].fill(0);
    let mut decoder = open(file).unwrap();
    let claimed = decoder.format().duration.unwrap();
    assert!(claimed > Duration::from_secs(4), "{claimed:?}");
    assert_eq!(read_all(&mut decoder)[..whole.len()], whole);
}

#[test]
fn damage_costs_only_the_damaged_part() {
    for name in ["sweep.flac", "sweep.m4a"] {
        let (_, whole) = decode(name);
        let mut file = audio(name);
        // The sample table of an m4a file is at its end.
        let at = file.len() / 3;
        file[at..at + 500].fill(0x55);
        let rest = read_all(&mut open(file).unwrap());
        assert_eq!(rest.len(), whole.len(), "{name}");
        let tail = whole.len() - 20_000;
        assert_eq!(rest[tail..], whole[tail..], "{name}");
    }
}

#[test]
fn what_is_not_a_number_is_silent() {
    let mut samples = tone(TONE, 48_000, 0.5, 0, 9600);
    let mut expected = samples.clone();
    for (at, bad) in [(1001, f32::NAN), (2002, f32::INFINITY), (3003, 1e38)] {
        samples[at] = bad;
        expected[at] = 0.0;
    }
    let decoded = read_all(&mut open(wav(48_000, &samples)).unwrap());
    assert!(decoded == expected);
}

/// Otherwise the claimed duration would be filled with silence until the memory
/// runs out.
#[test]
fn a_file_that_claims_to_be_endless_is_not() {
    let (_, whole) = decode("sweep.aac");
    let mut packets = mp4_files::packets("sweep.aac");
    packets[5].fill(0x55);
    let config = [0x12, 0x08];
    let mut file = mp4_files::mp4(&packets, &config, 44_100, &Default::default());
    // The duration of a packet follows the version, the number of entries and
    // the number of packets.
    let table = file.windows(4).position(|four| four == b"stts").unwrap();
    file[table + 16..table + 20].copy_from_slice(&[1, 0, 0, 0]);
    let mut decoder = open(file).unwrap();
    let mut samples = Vec::new();
    while samples.len() < 2 * whole.len() && decoder.read(&mut samples).unwrap() {}
    assert!(samples.len() < 2 * whole.len(), "{}", samples.len());
}

#[test]
fn surround_is_mixed_down() {
    // Only the center and LFE channels contain sound.
    let (_, samples) = decode("surround.flac");
    for channel in [left(&samples), right(&samples)] {
        let tone = fit(&channel, TONE, 44_100);
        assert!((tone.amplitude - 0.5 / 2f64.sqrt()).abs() < 0.001);
        assert!(tone.rest < 0.001, "the LFE channel must be left out");
    }
}

#[test]
fn what_cannot_be_decoded_is_named() {
    let failure = |file| match open(file) {
        Err(error) => error,
        Ok(decoder) => panic!("{:?}", decoder.format()),
    };
    let dolby = audio("dolby.mp4");
    let bare = [&[0x0b, 0x77][..], &[0; 100]].concat();
    let codec = dolby.windows(4).position(|four| four == b"ec-3").unwrap();
    let mut vivid = dolby.clone();
    vivid[codec..codec + 4].copy_from_slice(b"av3a");
    for (file, what) in [
        (dolby, Unsupported::Dolby),
        (bare, Unsupported::Dolby),
        (vivid, Unsupported::AudioVivid),
    ] {
        assert!(matches!(failure(file), Error::Unsupported(it) if it == what));
    }
    let page = b"<html>Not found</html>".to_vec();
    assert!(matches!(failure(page), Error::Unrecognized));
    let cut = audio("first.m4a")[..100].to_vec();
    assert!(matches!(failure(cut), Error::Damaged(_)));
}
