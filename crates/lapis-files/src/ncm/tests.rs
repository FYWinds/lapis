use std::{env, fs, path::PathBuf};

use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;

use super::*;
use crate::{
    note::{Note, NoteKind},
    tags,
    testing::{md5, unhex},
    text::hex,
};

fn vectors() -> Value {
    serde_json::from_str(include_str!("../../testdata/ncm.json")).unwrap()
}

/// In base64 there, like in the source.
fn key(vectors: &Value) -> Vec<u8> {
    STANDARD.decode(text(&vectors["box_key"])).unwrap()
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}

fn put(dir: &tempfile::TempDir, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.path().join(name);
    fs::write(&path, bytes).unwrap();
    path
}

#[test]
fn a_file_is_read_as_it_was_made() {
    let vectors = vectors();
    let made = &vectors["container"];
    let dir = tempfile::tempdir().unwrap();
    let path = put(&dir, "a", &STANDARD.decode(text(&made["file"])).unwrap());

    let file = NcmFile::open(&path).unwrap();
    assert_eq!(file.key(), key(made));
    assert_eq!(file.note(), Some(text(&made["comment"])));
    assert_eq!(hex(&file.cover().unwrap().unwrap()), text(&made["cover"]));
    let note = Note::parse(file.note().unwrap()).unwrap();
    assert_eq!(note.kind, NoteKind::Song);
    assert_eq!(note.json, text(&made["meta_json"]));

    // There is room after the cover that is no part of the sound.
    let sound = unhex(text(&made["audio"]));
    assert_eq!(file.start, made["audio_offset"].as_u64().unwrap());
    assert_eq!(file.size(), sound.len() as u64);
    let mut read = vec![0; sound.len() + 10];
    assert_eq!(file.read_at(0, &mut read).unwrap(), sound.len());
    assert_eq!(read[..sound.len()], sound);
}

#[test]
fn a_file_is_written_as_the_service_writes_it() {
    let vectors = vectors();
    let made = &vectors["container"];
    let expected = STANDARD.decode(text(&made["file"])).unwrap();
    let cover = unhex(text(&made["cover"]));
    let sound = unhex(text(&made["audio"]));
    let mut written = Vec::new();
    write(
        &mut written,
        &key(made),
        text(&made["comment"]),
        &cover,
        &*sound,
    )
    .unwrap();

    // Apart from the room after the cover, which nobody needs.
    let start = made["audio_offset"].as_u64().unwrap() as usize;
    let area = made["cover_area"].as_u64().unwrap() as usize;
    let lengths = start - area - 8;
    assert_eq!(written[..lengths], expected[..lengths]);
    let length = (cover.len() as u32).to_le_bytes();
    assert_eq!(written[lengths..lengths + 8], [length, length].concat());
    assert_eq!(written[lengths + 8..][..cover.len()], cover);
    assert_eq!(written[lengths + 8 + cover.len()..], expected[start..]);
}

#[test]
fn the_key_scrambles_as_specified() {
    let vectors = vectors();
    let stream = &vectors["keystream"];
    let key = key(stream);
    assert_eq!(hex(&state(&key)), text(&stream["box"]));
    assert_eq!(hex(&mask(&key)), text(&stream["table"]));
}

#[test]
fn reading_can_start_anywhere() {
    let sound: Vec<u8> = (0..100_000).map(|_| fastrand::u8(..)).collect();
    let mut bytes = Vec::new();
    write(&mut bytes, &new_key(), "", &[1, 2, 3], &*sound).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let file = AudioFile::open(put(&dir, "a", &bytes)).unwrap();
    assert_eq!(file.size(), sound.len() as u64);
    assert_eq!(file.ncm().unwrap().note(), None);
    for _ in 0..500 {
        let at = fastrand::usize(..sound.len() + 100);
        let mut buf = vec![0; fastrand::usize(..5000)];
        let count = file.read_at(at as u64, &mut buf).unwrap();
        let expected = &sound[at.min(sound.len())..(at + buf.len()).min(sound.len())];
        assert_eq!(buf[..count], *expected, "from {at}");
    }
    assert_eq!(file.read_at(u64::MAX, &mut [0; 9]).unwrap(), 0);
}

#[test]
fn a_damaged_file_is_refused_or_read_but_nothing_worse() {
    let vectors = vectors();
    let good = STANDARD
        .decode(text(&vectors["container"]["file"]))
        .unwrap();
    let start = vectors["container"]["audio_offset"].as_u64().unwrap() as usize;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a");
    let check = |bytes: &[u8]| {
        fs::write(&path, bytes).unwrap();
        let file = NcmFile::open(&path)?;
        assert!(file.size() <= bytes.len() as u64);
        let _ = file.cover();
        let _ = file.note().and_then(Note::parse);
        file.read_at(0, &mut [0; 4096])?;
        Ok::<(), NcmError>(())
    };
    // Cut off anywhere in front of the sound.
    for length in 0..start {
        assert!(check(&good[..length]).is_err(), "{length} bytes");
    }
    // The lengths, as large as they can be.
    let key_length = u32::from_le_bytes(good[10..14].try_into().unwrap()) as usize;
    let note_at = 14 + key_length;
    let area_at = start - 60 - 8;
    for at in [10, note_at, area_at, area_at + 4] {
        for value in [u32::MAX, i32::MAX as u32, 21_000_000, 0] {
            let mut bytes = good.clone();
            bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
            // Without a cover the file is still a good one.
            assert_eq!(check(&bytes).is_ok(), at == area_at + 4 && value == 0);
        }
    }
    // Single bytes: the checksum finds those in front of it.
    for _ in 0..2000 {
        let mut bytes = good.clone();
        let at = fastrand::usize(..start);
        bytes[at] ^= fastrand::u8(1..);
        let result = check(&bytes);
        assert!(at >= area_at || result.is_err(), "byte {at}");
    }
    // Nothing that is right.
    for _ in 0..2000 {
        let mut bytes = good[..fastrand::usize(..200)].to_vec();
        bytes
            .iter_mut()
            .skip(10)
            .for_each(|b| *b = fastrand::u8(..));
        assert!(check(&bytes).is_err());
    }
}

/// Files of the service's own client, only read.
/// `LAPIS_NCM_SAMPLES=<directory> cargo test --release -p lapis-files -- --ignored samples --nocapture`
#[test]
#[ignore = "needs files of the service's own client"]
fn samples_are_read_and_written_the_same() {
    let dir = env::var_os("LAPIS_NCM_SAMPLES").expect("LAPIS_NCM_SAMPLES is not set");
    let mut paths = vec![PathBuf::from(dir)];
    let (mut sealed, mut same_digest, mut plain, mut plain_notes) = (0, 0, 0, 0);
    while let Some(path) = paths.pop() {
        if path.is_dir() {
            let inside = fs::read_dir(path).unwrap();
            paths.extend(inside.map(|entry| entry.unwrap().path()));
            continue;
        }
        match path.extension().and_then(|extension| extension.to_str()) {
            Some("ncm") => sealed += 1,
            Some("mp3" | "flac" | "m4a") => {
                plain += 1;
                let info = tags::read(&path).unwrap();
                assert_eq!(info.problem, None, "plain file {plain}");
                if let Some(text) = info.note {
                    plain_notes += 1;
                    let note = Note::parse(&text).unwrap();
                    assert!(
                        note.text() == *text,
                        "the note of plain file {plain} differs"
                    );
                    assert!(note.song().is_some(), "the song of plain file {plain}");
                }
                continue;
            }
            _ => continue,
        }
        let original = fs::read(&path).unwrap();
        // Not the name: the output may be shown to somebody.
        let file = NcmFile::open(&path).unwrap_or_else(|error| panic!("file {sealed}: {error}"));
        let mut sound = vec![0; file.size() as usize];
        assert_eq!(file.read_at(0, &mut sound).unwrap(), sound.len());
        let cover = file.cover().unwrap().unwrap_or_default();
        let mut written = Vec::with_capacity(original.len());
        let text = file.note().unwrap_or("");
        write(&mut written, file.key(), text, &cover, &*sound).unwrap();
        assert!(written == original, "file {sealed} differs");

        let note = Note::parse(text).unwrap_or_else(|| panic!("the note of file {sealed}"));
        assert!(note.text() == text, "the note of file {sealed} differs");
        let song = note
            .song()
            .unwrap_or_else(|| panic!("the song of file {sealed}"));
        // Only of a file without any tags: it is that of what the service sent.
        let digest = song.md5.unwrap_or_default();
        same_digest += usize::from(digest.eq_ignore_ascii_case(&md5(&sound)));
    }
    println!("{sealed} sealed files, {same_digest} of them with the digest that is noted");
    println!("{plain} plain files, {plain_notes} of them with a note");
    assert!(sealed + plain > 0);
}
