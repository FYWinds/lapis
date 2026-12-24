use std::{fs, path::PathBuf};

use lofty::{
    config::WriteOptions,
    id3::v2::{CommentFrame, ExtendedTextFrame},
    tag::TagExt,
};

use super::*;
use crate::{
    label::{NewTags, label},
    ncm,
    note::NoteKind,
    testing,
};

fn put(dir: &tempfile::TempDir, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.path().join(name);
    fs::write(&path, bytes).unwrap();
    path
}

fn note() -> String {
    let json = r#"{"musicId":"7","musicName":"歌","artist":[["甲","1"],["乙","2"]],"album":"集"}"#;
    let (kind, json) = (NoteKind::Song, json.into());
    Note { kind, json }.text()
}

/// Loads one of the test files of the decoder.
fn audio(name: &str) -> Vec<u8> {
    let tests = concat!(env!("CARGO_MANIFEST_DIR"), "/../lapis-audio/tests/audio");
    fs::read(Path::new(tests).join(name)).unwrap()
}

fn find(file: &[u8], what: &[u8]) -> usize {
    let mut places = file.windows(what.len());
    places.position(|window| window == what).unwrap()
}

/// An M4A file with its metadata before the audio, as in a stream.
fn m4a() -> Vec<u8> {
    let mut file = audio("first.m4a");
    let (sound, end) = (find(&file, b"mdat") - 4, find(&file, b"moov") - 4);
    file[sound..].rotate_left(end - sound);
    let chunk = find(&file, b"mdat") as u32 + 4;
    let place = find(&file, b"stco") + 12;
    file[place..place + 4].copy_from_slice(&chunk.to_be_bytes());
    file
}

#[test]
fn what_is_written_can_be_read() {
    let dir = tempfile::tempdir().unwrap();
    let note = note();
    let tags = NewTags {
        title: "歌",
        artist: "甲/乙",
        album: "集",
        number: 4,
        note: Some(&note),
        cover: Some(b"\xFF\xD8\xFFpicture"),
        ..NewTags::default()
    };
    for (name, bytes) in [
        ("a.mp3", testing::mp3(9)),
        ("a.flac", testing::flac(9)),
        ("a.m4a", m4a()),
    ] {
        let old = put(&dir, "old", &bytes);
        let bare = read(&old).unwrap();
        let new = dir.path().join(name);
        assert!(label(&old, &new, &tags).unwrap());
        let info = read(&new).unwrap();
        assert_eq!((info.problem, info.duration), (None, bare.duration));
        assert_eq!(
            info.tags,
            Tags {
                title: "歌".into(),
                artists: ["甲".into(), "乙".into()].into(),
                album: "集".into(),
                number: 4,
                ..Tags::default()
            },
            "{name}"
        );
        assert_eq!(info.note.as_deref(), Some(&*note), "{name}");
        assert_eq!(cover(&new).unwrap().unwrap(), tags.cover.unwrap(), "{name}");
        // The audio is unchanged, and its offset in the file is correct.
        let after = fs::read(&new).unwrap();
        let sound = &bytes[bytes.len() - 800..];
        assert!(after.windows(sound.len()).any(|w| w == sound), "{name}");
        if info.format == Format::M4a {
            let at = find(&after, b"stco") + 12;
            let chunk = u32::from_be_bytes(after[at..at + 4].try_into().unwrap()) as usize;
            assert_eq!(after[chunk - 4..chunk], *b"mdat");
        }
    }
}

#[test]
fn other_tags_of_a_file_stay() {
    let dir = tempfile::tempdir().unwrap();
    let path = put(&dir, "a.mp3", &testing::mp3(9));
    // ID3v2.3 and ID3v2.4.
    for version_3 in [true, false] {
        let mut tag = Id3v2Tag::new();
        for (id, text) in [("TIT2", "old"), ("TCON", "Pop"), ("TPE2", "群星")] {
            let id = FrameId::Valid(Cow::Borrowed(id));
            let frame = TextInformationFrame::new(id, TextEncoding::UTF16, text);
            tag.insert(Frame::Text(frame));
        }
        tag.insert(Frame::UserText(ExtendedTextFrame::new(
            TextEncoding::UTF16,
            "replaygain_track_gain",
            "-6.50 dB",
        )));
        let old = CommentFrame::new(TextEncoding::Latin1, *b"eng", "", "an old comment");
        tag.insert(Frame::Comment(old));
        let options = WriteOptions::new().use_id3v23(version_3);
        tag.save_to_path(&path, options).unwrap();
        assert_eq!(read(&path).unwrap().gain, Some(-6.5));
        let new = dir.path().join("new.mp3");
        let note = note();
        let tags = NewTags {
            title: "new",
            note: Some(&note),
            ..NewTags::default()
        };
        label(&path, &new, &tags).unwrap();
        let info = read(&new).unwrap();
        assert_eq!(&*info.tags.title, "new");
        assert_eq!(&*info.tags.album_artist, "群星");
        assert_eq!(info.note, Some(note.into()));
        let bytes = fs::read(&new).unwrap();
        let has = |text: &[u8]| bytes.windows(text.len()).any(|w| w == text);
        assert!(has(b"TCON") && !has(b"an old comment"), "{version_3}");
    }
}

#[test]
fn a_tag_in_front_of_the_wrong_kind_of_file_is_read() {
    let dir = tempfile::tempdir().unwrap();
    // The tag of an MP3 file, followed by an M4A file.
    let note = note();
    let tags = NewTags {
        title: "歌",
        note: Some(&note),
        cover: Some(b"picture"),
        ..NewTags::default()
    };
    let bare = put(&dir, "bare", &testing::mp3(1));
    let new = dir.path().join("a.mp3");
    label(&bare, &new, &tags).unwrap();
    let mut bytes = fs::read(&new).unwrap();
    bytes.truncate(find(&bytes, &[0xFF, 0xFB]));
    let inside = m4a();
    bytes.extend(&inside);
    fs::write(&new, bytes).unwrap();

    let info = read(&new).unwrap();
    assert_eq!((info.format, info.problem), (Format::M4a, None));
    assert_eq!((&*info.tags.title, info.note), ("歌", Some(note.into())));
    assert_eq!(cover(&new).unwrap().unwrap(), b"picture");
    // For playback, the file starts after the tag.
    let file = AudioFile::open(&new).unwrap();
    assert_eq!(file.size(), inside.len() as u64);
    let mut start = [0; 100];
    file.read_at(0, &mut start).unwrap();
    assert_eq!(start, inside[..100]);
}

#[test]
fn sound_far_behind_the_tag_is_found() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = [vec![0; 5000], testing::mp3(9)].concat();
    let info = read(&put(&dir, "a.mp3", &bytes)).unwrap();
    assert_eq!((info.format, info.problem), (Format::Mp3, None));
    // The extension alone does not make it a valid file.
    let info = read(&put(&dir, "b.mp3", &[b'x'; 5000])).unwrap();
    assert_eq!(info.problem, Some(Problem::Damaged));
}

#[test]
fn a_sealed_file_tells_what_is_inside() {
    let dir = tempfile::tempdir().unwrap();
    let mut bytes = Vec::new();
    let sound = testing::flac(9);
    ncm::write(&mut bytes, &ncm::new_key(), &note(), b"cover", &*sound).unwrap();
    let path = put(&dir, "a.ncm", &bytes);
    let info = read(&path).unwrap();
    assert_eq!((info.format, info.sealed), (Format::Flac, true));
    assert_eq!((info.problem, info.duration.unwrap().as_secs()), (None, 9));
    assert_eq!((&*info.tags.title, info.tags.artists.len()), ("歌", 2));
    assert_eq!(cover(&path).unwrap().unwrap(), b"cover");
}

#[test]
fn what_plays_is_told_from_what_does_not() {
    let dir = tempfile::tempdir().unwrap();
    for (name, from, format, seconds) in [
        ("a.ogg", "first.ogg", Format::Ogg, 0.756),
        ("a.m4a", "first-alac.m4a", Format::M4a, 0.756),
        ("a.aac", "sweep.aac", Format::Aac, 6.0),
        // HE-AAC declares half of its sample rate, and one of these files even has
        // the wrong extension.
        ("a.aac", "he.aac", Format::Aac, 1.65),
        ("a.mp3", "he.m4a", Format::M4a, 1.65),
    ] {
        let info = read(&put(&dir, name, &audio(from))).unwrap();
        assert_eq!((info.format, info.problem), (format, None), "{from}");
        assert_eq!(info.sample_rate, 44_100, "{from}");
        let length = info.duration.unwrap().as_secs_f64();
        assert!((length - seconds).abs() < 0.2, "{from}: {length}");
    }
    let problem = |name, bytes: &[u8]| read(&put(&dir, name, bytes)).unwrap().problem;
    assert_eq!(
        problem("dolby.mp4", &audio("dolby.mp4")),
        Some(Problem::Unsupported)
    );
    assert_eq!(problem("a.wma", &[7; 99]), Some(Problem::Unsupported));
    assert_eq!(problem("a.flac", b"fLaC\0\0\0"), Some(Problem::Damaged));
}

#[test]
fn quality_goes_by_the_sound() {
    use Quality::*;

    let quality = |format, (sample_rate, bit_depth), bitrate, noted: u32| {
        let json = format!(r#"{{"musicId":1,"bitrate":{noted}}}"#);
        let kind = NoteKind::Song;
        let info = FileInfo {
            format,
            sample_rate,
            bit_depth,
            bitrate,
            note: Some(Note { kind, json }.text().into()),
            ..FileInfo::damaged(Path::new(""))
        };
        info.quality()
    };
    let (mp3, flac) = (Format::Mp3, Format::Flac);
    // The note is not trusted over the audio itself.
    assert_eq!(quality(mp3, (44_100, 0), 128_000, 999_000), Standard);
    assert_eq!(quality(flac, (96_000, 24), 1_500_000, 999_000), HiRes);
    // Lossless audio stays lossless even at a low bit rate.
    assert_eq!(quality(flac, (44_100, 16), 300_000, 0), Lossless);
    // Only the note distinguishes the levels above Hi-Res.
    assert_eq!(quality(flac, (192_000, 24), 4_000_000, 4_999_000), JyMaster);
    // Records of older versions have no sample rate or bit depth.
    assert_eq!(quality(flac, (0, 0), 900_000, 0), Lossless);
}
