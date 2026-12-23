use std::{f64::consts::TAU, sync::Arc};

use super::*;
use crate::{
    source::Interrupt,
    testing::{CUT, Memory, SECOND, TONE, audio, db, fit, frequency, left, right, tone, wav},
};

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

/// Decodes the 1 kHz tone and compares it with what was encoded, sample by
/// sample: a wrong cut shows as a wrong phase.
fn check_tone(name: &str, from: usize, frames: usize, codec: Codec, min_snr: f64) {
    let (format, samples) = decode(name);
    let rate = format.sample_rate;
    assert_eq!(format.codec, codec, "{name}");
    assert_eq!(format.channels, 2, "{name}");
    assert_eq!(samples.len() / 2, frames, "{name}: length");
    assert_eq!(format.duration, Some(duration(frames as u64, rate)));

    let found = frequency(&left(&samples), TONE, rate);
    // Codecs cannot do much at a hard edge; that is not what this is about.
    let edge = 1200.min(frames / 4);
    let inside = edge..frames - edge;
    let tone = fit(&left(&samples)[inside.clone()], TONE, rate);
    let other = fit(&right(&samples)[inside], TONE, rate);
    let step = TAU * TONE / f64::from(rate);
    let late = step * (from + edge) as f64 - tone.phase;
    let late = (late + 0.5 * TAU).rem_euclid(TAU) - 0.5 * TAU;
    let (late, clean) = (late / step, db(tone.amplitude / 2f64.sqrt() / tone.rest));
    println!("{name}: {found:.4} Hz, late by {late:.4} samples, noise at -{clean:.0} dB");
    assert!((found - TONE).abs() < 0.05, "{name}: {found} Hz");
    assert!(late.abs() < 0.01, "{name}: late by {late}");
    assert!(clean > min_snr, "{name}: noise at -{clean} dB");
    // LAME turns everything down by a twentieth, and Vorbis is not that exact.
    let (amplitude, tolerance) = match codec {
        Codec::Mp3 => (0.475, 0.002),
        Codec::Vorbis => (0.5, 0.005),
        _ => (0.5, 0.002),
    };
    assert!(
        (tone.amplitude - amplitude).abs() < tolerance,
        "{name}: {tone:?}"
    );
    assert!(
        (other.amplitude - amplitude / 2.0).abs() < tolerance / 2.0,
        "{name}: {other:?}"
    );
}

#[test]
fn every_format_gives_back_exactly_what_was_encoded() {
    for (half, from, frames) in [("first", 0, CUT), ("second", CUT, SECOND)] {
        check_tone(&format!("{half}.mp3"), from, frames, Codec::Mp3, 45.0);
        check_tone(&format!("{half}.m4a"), from, frames, Codec::Aac, 40.0);
        check_tone(&format!("{half}.flac"), from, frames, Codec::Flac, 85.0);
        check_tone(&format!("{half}-alac.m4a"), from, frames, Codec::Alac, 85.0);
        check_tone(&format!("{half}.ogg"), from, frames, Codec::Vorbis, 40.0);
    }
    check_tone("hires.flac", 0, 19200, Codec::Flac, 120.0);
    let (format, _) = decode("hires.flac");
    assert_eq!((format.sample_rate, format.bits), (192_000, Some(24)));

    let samples = tone(TONE, 48_000, 0.5, 0, 9600);
    let mut decoder = open(wav(48_000, &samples)).unwrap();
    assert_eq!(read_all(&mut decoder), samples);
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
        "sweep-alac.m4a",
        "sweep.flac",
        "hires.flac",
    ] {
        let (_, all) = decode(name);
        let mut decoder = open(audio(name)).unwrap();
        let frames = all.len() / 2;
        let places = [
            frames / 2,
            100,
            frames - 50,
            frames / 3,
            frames * 9 / 10,
            0,
            1,
            frames / 3 + 1,
            frames - 1,
        ];
        for place in places {
            decoder.seek(place as u64).unwrap();
            assert_eq!(decoder.position(), place as u64);
            let rest = read_all(&mut decoder);
            assert_eq!(rest.len() / 2, frames - place, "{name} from {place}");
            let worst = rest
                .iter()
                .zip(&all[2 * place..])
                .map(|(a, b)| (a - b).abs())
                .fold(0.0, f32::max);
            assert!(worst < 1e-6, "{name} from {place}: off by {worst}");
        }
        decoder.seek(frames as u64 + 1000).unwrap();
        assert!(read_all(&mut decoder).is_empty());
    }
}

/// Without a container nothing tells the encoder's lead-in from the recording,
/// so that is there as well.
#[test]
fn aac_plays_without_a_container() {
    let (format, bare) = decode("sweep.aac");
    let (_, contained) = decode("sweep.m4a");
    assert_eq!((format.codec, format.channels), (Codec::Aac, 1));
    assert_eq!(bare.len() % 2048, 0);
    assert!(bare[2 * 1024..].starts_with(&contained));
    let claimed = format.duration.unwrap().as_secs_f64();
    let real = bare.len() as f64 / 2.0 / 44_100.0;
    assert!((claimed - real).abs() < 0.2, "{claimed} s, {real} s");
}

/// Where the network would have to start over.
#[test]
fn a_seek_does_not_read_everything_before() {
    for (name, most) in [
        ("sweep-cbr.mp3", 1),
        ("sweep-bare.mp3", 1),
        ("sweep.m4a", 1),
    ] {
        let source = Memory::complete(audio(name));
        let reader = SourceReader::new(source.clone(), Arc::new(Interrupt::default()));
        let mut decoder = Decoder::open(reader).unwrap();
        source.jumps();
        decoder
            .seek(4 * u64::from(decoder.format().sample_rate))
            .unwrap();
        decoder.read(&mut Vec::new()).unwrap();
        let jumps = source.jumps();
        assert!(jumps.len() <= most, "{name}: {jumps:?}");
        assert!(jumps.iter().all(|&jump| jump > 15_000), "{name}: {jumps:?}");
    }
}

#[test]
fn tags_before_the_sound_are_skipped() {
    for name in ["first.mp3", "first.flac", "sweep.aac"] {
        let (_, expected) = decode(name);
        let mut file = b"ID3\x04\0\0\0\0\x08\0".to_vec();
        file.extend([0; 1024]);
        file.extend(audio(name));
        assert_eq!(read_all(&mut open(file).unwrap()), expected, "{name}");
    }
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
fn damage_costs_only_the_damaged_part() {
    for name in [
        "sweep-cbr.mp3",
        "sweep.flac",
        "sweep.m4a",
        "sweep.aac",
        "sweep.ogg",
    ] {
        let (_, whole) = decode(name);
        let mut file = audio(name);
        // The table of an m4a file is at its end.
        let at = file.len() / 3;
        file[at..at + 500].fill(0x55);
        let rest = read_all(&mut open(file).unwrap());
        let tail = |samples: &[f32]| samples[samples.len() - 20_000..].to_vec();
        if ["sweep-cbr.mp3", "sweep.aac"].contains(&name) {
            // A frame whose header is gone is not missed by anybody.
            assert!(whole.len() - rest.len() <= 2 * 1152 * 4, "{name}");
        } else if name == "sweep.ogg" {
            // Pages are found by their checksums, and here the last one is not
            // found, which tells where in its last block the sound ends.
            assert!(rest.len().abs_diff(whole.len()) <= 2 * 1024);
        } else {
            assert_eq!(rest.len(), whole.len(), "{name}");
            assert_eq!(tail(&rest), tail(&whole), "{name}");
        }
    }
}

#[test]
fn surround_is_mixed_down() {
    let (format, samples) = decode("surround.flac");
    assert_eq!(format.channels, 6);
    for channel in [left(&samples), right(&samples)] {
        let tone = fit(&channel, TONE, 44_100);
        assert!((tone.amplitude - 0.5 / 2f64.sqrt()).abs() < 0.001);
        assert!(tone.rest < 0.001, "the low-frequency channel is left out");
    }
}

#[test]
fn what_cannot_be_decoded_is_named() {
    let unsupported = |file| match open(file) {
        Err(Error::Unsupported(what)) => what,
        Err(error) => panic!("{error:?}"),
        Ok(decoder) => panic!("{:?}", decoder.format()),
    };
    assert_eq!(unsupported(audio("dolby.mp4")), Unsupported::Dolby);
    assert_eq!(unsupported(audio("dolby.ec3")), Unsupported::Dolby);
    let mut vivid = audio("dolby.mp4");
    let codec = vivid.windows(4).position(|four| four == b"ec-3").unwrap();
    vivid[codec..codec + 4].copy_from_slice(b"av3a");
    assert_eq!(unsupported(vivid), Unsupported::AudioVivid);
    assert!(matches!(
        unsupported(audio("surround.m4a")),
        Unsupported::Other(_)
    ));

    // However it is marked, or not.
    for name in ["he.aac", "he-v2.aac", "he.m4a"] {
        assert_eq!(
            unsupported(audio(name)),
            Unsupported::Other("HE-AAC".into())
        );
    }

    for nothing in [
        b"".to_vec(),
        b"<html>Not found</html>".to_vec(),
        vec![0; 5000],
    ] {
        assert!(matches!(open(nothing), Err(Error::Unrecognized)));
    }
    let mut cut = audio("first.m4a");
    cut.truncate(100);
    assert!(matches!(open(cut), Err(Error::Damaged(_))));
}

mod gaps {
    use super::super::mp4::{self, Mp4};

    fn atom(kind: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
        let body = parts.concat();
        let mut atom = (body.len() as u32 + 8).to_be_bytes().to_vec();
        atom.extend(kind);
        atom.extend(body);
        atom
    }

    fn words(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|word| word.to_be_bytes()).collect()
    }

    /// A file with a track of 100 packets of 1024 samples.
    fn file(edits: &[u32], note: Option<&str>) -> Mp4 {
        let elst = atom(
            b"elst",
            &[&words(&[0, edits.len() as u32 / 3]), &words(edits)],
        );
        let stbl = atom(
            b"stbl",
            &[
                &atom(b"stsd", &[&words(&[0, 1]), &atom(b"mp4a", &[&[0; 28]])]),
                &atom(b"stts", &[&words(&[0, 1, 100, 1024])]),
            ],
        );
        let mdia = atom(
            b"mdia",
            &[
                &atom(b"mdhd", &[&words(&[0, 0, 0, 44_100, 0, 0])]),
                &atom(b"hdlr", &[&words(&[0, 0]), b"soun", &[0; 13]]),
                &atom(b"minf", &[&stbl]),
            ],
        );
        let udta = note.map_or(Vec::new(), |note| {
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
        let mvhd = atom(b"mvhd", &[&words(&[0, 0, 0, 1000, 0])]);
        let trak = atom(b"trak", &[&atom(b"edts", &[&elst]), &mdia]);
        let moov = atom(b"moov", &[&mvhd, &trak, &udta]);
        let file = [atom(b"ftyp", &[b"M4A "]), moov].concat();
        mp4::read(std::io::Cursor::new(file)).unwrap()
    }

    fn gaps(edits: &[u32], note: Option<&str>) -> (u64, Option<u64>) {
        let mp4 = file(edits, note);
        assert_eq!((&mp4.codec, mp4.timescale), (b"mp4a", 44_100));
        (mp4.skip, mp4.length)
    }

    #[test]
    fn come_from_itunes_or_the_edit_list_or_the_tables() {
        // All of the track, as closely as milliseconds can say it.
        assert_eq!(gaps(&[2299, 1024, 0x10000], None), (1024, Some(101_376)));
        // Clearly less than the track.
        assert_eq!(gaps(&[1000, 1024, 0x10000], None), (1024, Some(44_100)));
        // An empty stretch comes first.
        assert_eq!(
            gaps(&[50, u32::MAX, 0x10000, 1000, 2112, 0x10000], None),
            (2112, Some(44_100))
        );
        let note = " 00000000 00000840 000001CA 0000000000018000 00000000";
        assert_eq!(
            gaps(&[1000, 1024, 0x10000], Some(note)),
            (0x840, Some(0x18000))
        );
        assert_eq!(gaps(&[], None), (0, Some(102_400)));
    }
}

/// Whatever is in a file, decoding it ends, and with a result.
#[test]
fn no_damage_makes_it_panic() {
    let mut random = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = move |below: usize| {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        (random % below as u64) as usize
    };
    for name in [
        "first.mp3",
        "sweep-vbr.mp3",
        "first.m4a",
        "surround.flac",
        "sweep.flac",
        "first.ogg",
        "first-alac.m4a",
        "sweep.aac",
    ] {
        let whole = audio(name);
        for _ in 0..60 {
            let mut file = whole.clone();
            // Mostly at the ends, where the tables are.
            let area = [file.len(), 600][next(2)];
            for _ in 0..=next(8) {
                let at = next(area);
                let at = [at, file.len() - 1 - at][next(2)];
                file[at] = next(256) as u8;
            }
            if next(4) == 0 {
                file.truncate(next(whole.len()));
            }
            let Ok(mut decoder) = open(file) else {
                continue;
            };
            let mut samples = Vec::new();
            for place in [0, next(100_000), next(10_000)] {
                let _ = decoder.seek(place as u64);
                samples.clear();
                while samples.len() < 1 << 20 && decoder.read(&mut samples).is_ok_and(|more| more) {
                }
            }
        }
    }
}

#[test]
fn a_tag_that_was_never_filled_in_counts_as_none() {
    for (name, id) in [("sweep-cbr.mp3", b"Info"), ("sweep-vbr.mp3", b"Xing")] {
        let mut file = audio(name);
        let whole = read_all(&mut open(file.clone()).unwrap());
        let tag = file.windows(4).position(|four| four == id).unwrap();
        // The numbers of frames and bytes, after the flags.
        file[tag + 8..tag + 16].fill(0);
        let mut decoder = open(file).unwrap();
        let claimed = decoder.format().duration.unwrap();
        assert!(claimed > Duration::from_secs(4), "{name}: {claimed:?}");
        let samples = read_all(&mut decoder);
        assert_eq!(samples[..whole.len()], whole, "{name}");
    }
}

#[test]
fn what_is_not_a_number_is_silent() {
    let mut samples = tone(TONE, 48_000, 0.5, 0, 9600);
    let mut expected = samples.clone();
    for (at, bad) in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 1e38]
        .into_iter()
        .enumerate()
    {
        samples[1001 * (at + 1)] = bad;
        expected[1001 * (at + 1)] = 0.0;
    }
    let decoded = read_all(&mut open(wav(48_000, &samples)).unwrap());
    assert!(decoded == expected);
}
