use std::{fs, path::PathBuf};

use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;

use super::*;
use crate::{note::Note, testing::unhex, text::hex};

fn vectors() -> Value {
    serde_json::from_str(include_str!("../../testdata/ncm.json")).unwrap()
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}

fn bytes(value: &Value) -> Vec<u8> {
    STANDARD.decode(text(value)).unwrap()
}

fn put(dir: &tempfile::TempDir, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.path().join(name);
    fs::write(&path, bytes).unwrap();
    path
}

#[test]
fn a_file_is_read_as_it_was_made() {
    let made = &vectors()["container"];
    let dir = tempfile::tempdir().unwrap();
    let path = put(&dir, "a", &bytes(&made["file"]));

    let file = NcmFile::open(&path).unwrap();
    assert_eq!(file.key(), bytes(&made["box_key"]));
    assert_eq!(file.note(), Some(text(&made["comment"])));
    assert_eq!(hex(&file.cover().unwrap().unwrap()), text(&made["cover"]));

    // The padding after the cover is not part of the audio.
    let sound = unhex(text(&made["audio"]));
    assert_eq!(file.size(), sound.len() as u64);
    let mut read = vec![0; sound.len() + 10];
    assert_eq!(file.read_at(0, &mut read).unwrap(), sound.len());
    assert_eq!(read[..sound.len()], sound);
}

#[test]
fn a_file_is_written_as_the_service_writes_it() {
    let made = &vectors()["container"];
    let expected = bytes(&made["file"]);
    let cover = unhex(text(&made["cover"]));
    let sound = unhex(text(&made["audio"]));
    let mut written = Vec::new();
    let note = text(&made["comment"]);
    write(
        &mut written,
        &bytes(&made["box_key"]),
        note,
        &cover,
        &*sound,
    )
    .unwrap();

    // Everything except the unused padding after the cover is identical.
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
fn reading_can_start_anywhere() {
    // Longer than the write buffer.
    let sound: Vec<u8> = (0..70_000_u32).map(|n| (n * 31 / 8) as u8).collect();
    let mut bytes = Vec::new();
    write(&mut bytes, &new_key(), "", &[1, 2, 3], &*sound).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let file = AudioFile::open(put(&dir, "a", &bytes)).unwrap();
    for at in [0, 1, 255, 65_535, 69_000, 70_000, 70_001] {
        let mut buf = vec![0; 3000];
        let count = file.read_at(at as u64, &mut buf).unwrap();
        let expected = &sound[at.min(sound.len())..(at + buf.len()).min(sound.len())];
        assert_eq!(buf[..count], *expected, "from {at}");
    }
}

#[test]
fn a_damaged_file_is_refused_or_read_but_nothing_worse() {
    let made = &vectors()["container"];
    let good = bytes(&made["file"]);
    let start = made["audio_offset"].as_u64().unwrap() as usize;
    let area_at = start - made["cover_area"].as_u64().unwrap() as usize - 8;
    let dir = tempfile::tempdir().unwrap();
    let check = |bytes: &[u8]| {
        let file = NcmFile::open(put(&dir, "a", bytes))?;
        assert!(file.size() <= bytes.len() as u64);
        let _ = file.cover();
        let _ = file.note().and_then(Note::parse);
        file.read_at(0, &mut [0; 4096])?;
        Ok::<(), NcmError>(())
    };
    // Truncate the header, or change one byte in it. The checksum detects changes
    // to the part it covers.
    for at in (0..start).step_by(23) {
        assert!(check(&good[..at]).is_err(), "{at} bytes");
        let mut bytes = good.clone();
        bytes[at] ^= 0x55;
        let result = check(&bytes);
        assert!(at >= area_at || result.is_err(), "byte {at}");
    }
    // Set the length fields to very large values.
    let key_length = u32::from_le_bytes(good[10..14].try_into().unwrap()) as usize;
    for at in [10, 14 + key_length, area_at, area_at + 4] {
        for value in [u32::MAX, 21_000_000] {
            let mut bytes = good.clone();
            bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
            assert!(check(&bytes).is_err(), "{value} at {at}");
        }
    }
}
