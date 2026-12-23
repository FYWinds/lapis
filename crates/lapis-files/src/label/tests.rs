use std::fs;

use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;

use super::*;
use crate::testing::unhex;

fn vectors() -> Value {
    serde_json::from_str(include_str!("../../testdata/tags.json")).unwrap()
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}

fn bytes(value: &Value) -> Vec<u8> {
    STANDARD.decode(text(value)).unwrap()
}

fn labelled(from: &[u8], tags: &NewTags) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let (old, new) = (dir.path().join("old"), dir.path().join("new"));
    fs::write(&old, from).unwrap();
    assert!(label(&old, &new, tags).unwrap());
    assert_eq!(fs::read(&old).unwrap(), from);
    fs::read(&new).unwrap()
}

fn new_tags(vectors: &Value) -> NewTags<'_> {
    let tags = &vectors["tags"];
    NewTags {
        title: text(&tags["title"]),
        artist: text(&tags["artist"]),
        album: text(&tags["album"]),
        number: text(&tags["track"]).parse().unwrap(),
        disc: text(&tags["disc"]),
        note: None,
        cover: None,
    }
}

/// The same file without tags, with padding of the same size instead.
fn bare_flac(labelled: &[u8]) -> Vec<u8> {
    let vendor = b"reference libFLAC 1.3.2 20170101";
    let mut bare = labelled[..42].to_vec();
    let comments = [&32_u32.to_le_bytes(), &vendor[..], &[0; 4]].concat();
    bare.extend((4 << 24 | comments.len() as u32).to_be_bytes());
    bare.extend(comments);
    // Nothing follows the blocks in the vectors.
    let padding = labelled.len() - bare.len() - 4;
    bare.extend((0x81 << 24 | padding as u32).to_be_bytes());
    bare.resize(labelled.len(), 0);
    bare
}

#[test]
fn files_become_what_the_service_makes_of_them() {
    let vectors = vectors();
    let cover = bytes(&vectors["cover"]);
    let tags = new_tags(&vectors);
    let whole = |file: &'static str| NewTags {
        note: Some(text(&vectors[file]["comment"])),
        cover: Some(&cover),
        ..tags
    };
    let mp3 = labelled(&unhex(text(&vectors["mp3"]["audio"])), &whole("mp3"));
    assert_eq!(mp3, bytes(&vectors["mp3"]["file"]));

    let expected = bytes(&vectors["flac"]["file"]);
    assert_eq!(labelled(&bare_flac(&expected), &whole("flac")), expected);

    // The audio in an `.ncm` file has neither a note nor a cover.
    let expected = bytes(&vectors["ncm"]["inner"]);
    assert_eq!(labelled(&bare_flac(&expected), &tags), expected);
}
