//! `he-sweep.aac` contains a sweep with noise in both channels. `he.aac` and
//! `he-v2.aac` contain 1.5 seconds of the tone.

use super::{
    mp4_files::{Gaps, PACKET, RATE, mp4, packets},
    *,
};
use crate::testing::{db, rms};

/// A configuration with half the sample rate that does not mention SBR.
const UNMARKED: &[u8] = &[0x13, 0x90];

/// Returns how far the difference between two versions of the same audio is below
/// the first one, in dB. Only compares the lower half of the spectrum. The noise
/// in the upper half is synthesized and is not the same after every seek.
fn difference(a: &[f32], b: &[f32]) -> f64 {
    let smooth = |samples: &[f32]| -> Vec<f64> {
        let means = |samples: &[f64]| samples.windows(16).map(|part| part.iter().sum()).collect();
        let once: Vec<f64> = means(&left(samples));
        means(&once)
    };
    let (a, b) = (smooth(a), smooth(b));
    let rest: Vec<f64> = a.iter().zip(&b).map(|(a, b)| a - b).collect();
    db(rms(&a) / rms(&rest))
}

#[test]
fn all_of_it_plays_however_it_is_marked() {
    // Without any signaling, with an extension that older decoders ignore, or
    // with SBR declared first. The timescale of a track is either the rate of
    // the AAC-LC core or the full sample rate.
    for (name, config, timescale) in [
        ("he.aac", UNMARKED, RATE / 2),
        ("he.aac", &[0x13, 0x90, 0x56, 0xe5, 0xa0], RATE),
        ("he.aac", &[0x2b, 0x92, 0x08, 0x00], RATE / 2),
        ("he-v2.aac", &[0x13, 0x88], RATE / 2),
        ("he-v2.aac", &[0xeb, 0x8a, 0x08, 0x00], RATE),
    ] {
        let (format, bare) = decode(name);
        assert_eq!((format.sample_rate, format.channels), (RATE, 2), "{name}");
        let packets = packets(name);
        assert_eq!(bare.len() / 2, packets.len() * PACKET, "{name}");
        // An estimate based on the first packets.
        let length = duration(bare.len() as u64 / 2, RATE);
        let off = format.duration.unwrap().abs_diff(length);
        assert!(off < Duration::from_millis(300), "{name}: off by {off:?}");

        let file = mp4(&packets, config, timescale, &Gaps::default());
        let mut decoder = open(file).unwrap();
        let what = format!("{name}, {config:x?}, {timescale}");
        assert_eq!(decoder.format().sample_rate, RATE, "{what}");
        assert_eq!(decoder.format().duration, Some(length), "{what}");
        assert!(read_all(&mut decoder) == bare, "{what}");
    }
}

/// 1.5 seconds of the tone, starting at the beginning of a period.
#[test]
fn nothing_but_the_recording_plays() {
    const LENGTH: u32 = 3 * RATE / 4;
    let packets = packets("he.aac");
    // The encoder delay is 2048 samples of the AAC-LC core. The decoder delay is
    // not included in the iTunes tag, but it is in the edit list.
    let note = Gaps {
        note: Some([2048, LENGTH]),
        ..Gaps::default()
    };
    let edit = Gaps {
        edits: vec![[1500, 2048 + 481]],
        ..Gaps::default()
    };
    for gaps in [note, edit] {
        let mut decoder = open(mp4(&packets, UNMARKED, RATE / 2, &gaps)).unwrap();
        let samples = read_all(&mut decoder);
        assert_eq!(samples.len() / 2, 2 * LENGTH as usize);
        let tone = fit(&left(&samples)[2205..][..44_100], TONE, RATE);
        let late = (0.5 * TAU - tone.phase).rem_euclid(TAU) - 0.5 * TAU;
        let late = late / (TAU * TONE / f64::from(RATE));
        // The encoder itself is not more precise than this.
        assert!(late.abs() < 2.0, "late by {late}");
    }
    // An iTunes tag that includes the decoder delay. Skipping the delay again
    // would leave too little audio.
    let skip = 2048 + 481;
    let whole = packets.len() as u32 * PACKET as u32 / 2;
    let gaps = Gaps {
        note: Some([skip, whole - skip - 100]),
        ..Gaps::default()
    };
    let samples = read_all(&mut open(mp4(&packets, UNMARKED, RATE / 2, &gaps)).unwrap());
    let (_, bare) = decode("he.aac");
    assert!(samples == bare[2 * 2 * skip as usize..][..samples.len()]);
}

#[test]
fn a_seek_leads_to_the_place() {
    let name = "he-sweep.aac";
    let contained = mp4(&packets(name), UNMARKED, RATE / 2, &Gaps::default());
    let (_, all) = decode(name);
    let frames = all.len() / 2;
    for file in [audio(name), contained] {
        let mut decoder = open(file).unwrap();
        for place in [frames / 2, frames - 5000, frames / 3 + 1] {
            decoder.seek(place as u64).unwrap();
            let rest = read_all(&mut decoder);
            assert_eq!(rest.len() / 2, frames - place, "from {place}");
            let below = difference(&all[2 * place..][..8000], &rest[..8000]);
            assert!(below > 40.0, "from {place}: {below} dB");
        }
    }
}

#[test]
fn damage_is_silent_or_an_error() {
    let whole = packets("he-sweep.aac");
    let (_, good) = decode("he-sweep.aac");
    let damage = |from: usize, to: usize| {
        let mut packets = whole.clone();
        for packet in &mut packets[from..to] {
            packet.fill(0x55);
        }
        open(mp4(&packets, UNMARKED, RATE / 2, &Gaps::default())).unwrap()
    };
    let samples = read_all(&mut damage(30, 40));
    assert_eq!(samples.len(), good.len());
    // From the next SBR header on, the upper half can be decoded again.
    let after = 2 * PACKET * (40 + 25);
    assert!(difference(&good[after..], &samples[after..]) > 40.0);

    let mut decoder = damage(20, whole.len());
    let mut samples = Vec::new();
    let error = loop {
        match decoder.read(&mut samples) {
            Ok(true) => {}
            Ok(false) => panic!("garbage was played"),
            Err(error) => break error,
        }
    };
    assert!(matches!(error, Error::Damaged(_)), "{error:?}");
}
