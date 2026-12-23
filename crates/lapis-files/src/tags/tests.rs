use std::{fs, path::PathBuf};

use lofty::{
    config::WriteOptions,
    file::TaggedFile,
    id3::{
        v1::Id3v1Tag,
        v2::{CommentFrame, ExtendedTextFrame},
    },
    tag::{TagExt, TagType},
};

use super::*;
use crate::{
    label::{NewTags, label},
    ncm, testing,
};

fn put(dir: &tempfile::TempDir, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.path().join(name);
    fs::write(&path, bytes).unwrap();
    path
}

const NOTE: &str = r#"{"musicId":"7","musicName":"歌","artist":[["甲","1"],["乙","2"]],"album":"集","duration":61000}"#;

fn note() -> String {
    let json = NOTE.into();
    let kind = crate::note::NoteKind::Song;
    Note { kind, json }.text()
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
        disc: "1/2",
        note: Some(&note),
        cover: Some(b"\xFF\xD8\xFFpicture"),
    };
    let files = [
        ("a.mp3", testing::mp3(61), Format::Mp3, 1),
        ("a.flac", testing::flac(61), Format::Flac, 0),
        ("a.m4a", testing::m4a(61), Format::M4a, 0),
    ];
    for (name, bytes, format, disc) in files {
        let old = put(&dir, "old", &bytes);
        let bare = read(&old).unwrap();
        assert_eq!((bare.format, bare.problem), (format, None), "{name}");
        let length = bare.duration.unwrap().as_secs_f64();
        assert!((60.5..61.5).contains(&length), "{name}: {length}");
        assert_eq!(bare.tags, Tags::default());

        let new = dir.path().join(name);
        assert!(label(&old, &new, &tags).unwrap());
        let info = read(&new).unwrap();
        assert_eq!(
            info.tags,
            Tags {
                title: "歌".into(),
                artists: ["甲".into(), "乙".into()].into(),
                album: "集".into(),
                album_artist: "".into(),
                disc,
                number: 4,
            },
            "{name}"
        );
        assert_eq!(info.note.as_deref(), Some(&*note), "{name}");
        assert_eq!(info.duration, bare.duration, "{name}");
        assert_eq!(cover(&new).unwrap().unwrap(), tags.cover.unwrap(), "{name}");
        // The sound is the same, and where the file says it is.
        let after = fs::read(&new).unwrap();
        let sound = &bytes[bytes.len() - 5000..];
        let tail = if format == Format::Mp3 { 128 } else { 0 };
        assert!(after[..after.len() - tail].ends_with(sound), "{name}");
        if format == Format::M4a {
            let at = after.windows(4).position(|w| w == b"stco").unwrap() + 12;
            let chunk = u32::from_be_bytes(after[at..at + 4].try_into().unwrap()) as usize;
            assert_eq!(after[chunk - 4..chunk], *b"mdat");
        }
    }
}

#[test]
fn other_tags_of_a_file_stay() {
    let dir = tempfile::tempdir().unwrap();
    let path = put(&dir, "a.mp3", &testing::mp3(61));
    // An older and a newer version of the tag.
    for version_3 in [true, false] {
        let mut tag = Id3v2Tag::new();
        let text = |id, text| {
            let id = FrameId::Valid(Cow::Borrowed(id));
            Frame::Text(TextInformationFrame::new(id, TextEncoding::UTF16, text))
        };
        tag.insert(text("TIT2", "old"));
        tag.insert(text("TCON", "Pop"));
        tag.insert(text("TPE2", "群星"));
        tag.insert(Frame::UserText(ExtendedTextFrame::new(
            TextEncoding::UTF16,
            "replaygain_track_gain",
            "-6.50 dB",
        )));
        tag.insert(Frame::Comment(CommentFrame::new(
            TextEncoding::Latin1,
            *b"eng",
            "",
            "an old comment",
        )));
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
        let bytes = fs::read(&new).unwrap();
        assert_eq!(bytes[..5], *b"ID3\x03\0");
        let info = read(&new).unwrap();
        assert_eq!(&*info.tags.title, "new");
        assert_eq!(&*info.tags.album_artist, "群星");
        assert_eq!(info.note, Some(note.into()));
        let has = |text: &[u8]| bytes.windows(text.len()).any(|w| w == text);
        assert!(has(b"TCON") && !has(b"an old comment"), "{version_3}");
    }
}

#[test]
fn a_tag_in_front_of_the_wrong_kind_of_file_is_read() {
    let dir = tempfile::tempdir().unwrap();
    // The tag of an MP3 file, and something else behind it.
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
    let sound = bytes.windows(2).position(|w| w == [0xFF, 0xFB]).unwrap();
    bytes.truncate(sound);
    let inside = testing::m4a(61);
    bytes.extend(&inside);
    fs::write(&new, bytes).unwrap();

    let info = read(&new).unwrap();
    assert_eq!((info.format, info.problem), (Format::M4a, None));
    assert_eq!(
        (&*info.tags.title, info.duration.unwrap().as_secs()),
        ("歌", 61)
    );
    assert_eq!(info.note.as_deref(), Some(&*note));
    assert_eq!(cover(&new).unwrap().unwrap(), b"picture");
    // Whoever plays it only sees what is behind the tag.
    let file = AudioFile::open(&new).unwrap();
    assert_eq!(file.size(), inside.len() as u64);
    let mut start = [0; 100];
    file.read_at(0, &mut start).unwrap();
    assert_eq!(start, inside[..100]);
}

#[test]
fn sound_far_behind_the_tag_is_found() {
    let dir = tempfile::tempdir().unwrap();
    let bare = put(&dir, "bare", &testing::mp3(61));
    let path = dir.path().join("a.mp3");
    let tags = NewTags {
        title: "歌",
        ..NewTags::default()
    };
    label(&bare, &path, &tags).unwrap();
    let mut bytes = fs::read(&path).unwrap();
    let sound = bytes.windows(2).position(|w| w == [0xFF, 0xFB]).unwrap();
    bytes.splice(sound..sound, [0; 5000]);
    fs::write(&path, bytes).unwrap();
    let info = read(&path).unwrap();
    assert_eq!((info.format, info.problem), (Format::Mp3, None));
    assert_eq!(
        (&*info.tags.title, info.duration.unwrap().as_secs()),
        ("歌", 60)
    );
    // The name alone makes no song.
    let path = put(&dir, "b.mp3", &[b'x'; 5000]);
    assert_eq!(read(&path).unwrap().problem, Some(Problem::Damaged));
}

#[test]
fn what_one_tag_lacks_another_has() {
    let dir = tempfile::tempdir().unwrap();
    let path = put(&dir, "a.mp3", &testing::mp3(61));
    let mut old = Id3v1Tag::new();
    old.title = Some("old title".into());
    old.album = Some("old album".into());
    old.save_to_path(&path, WriteOptions::new()).unwrap();
    let mut tag = Id3v2Tag::new();
    tag.set_title("title".into());
    tag.save_to_path(&path, WriteOptions::new()).unwrap();
    let tags = read(&path).unwrap().tags;
    assert_eq!((&*tags.title, &*tags.album), ("title", "old album"));
}

#[test]
fn a_sealed_file_tells_what_is_inside() {
    let dir = tempfile::tempdir().unwrap();
    let mut bytes = Vec::new();
    let sound = testing::flac(61);
    ncm::write(&mut bytes, &ncm::new_key(), &note(), b"cover", &*sound).unwrap();
    let path = put(&dir, "a.ncm", &bytes);
    let info = read(&path).unwrap();
    assert_eq!((info.format, info.sealed), (Format::Flac, true));
    assert_eq!((info.problem, info.duration.unwrap().as_secs()), (None, 61));
    assert_eq!(&*info.tags.title, "歌");
    assert_eq!(info.tags.artists.len(), 2);
    assert_eq!(cover(&path).unwrap().unwrap(), b"cover");

    bytes[20] ^= 1;
    let path = put(&dir, "b.ncm", &bytes);
    assert_eq!(read(&path).unwrap().problem, Some(Problem::Damaged));
}

/// One of the files that the decoders are tried with.
fn audio(name: &str) -> PathBuf {
    let tests = concat!(env!("CARGO_MANIFEST_DIR"), "/../lapis-audio/tests/audio");
    Path::new(tests).join(name)
}

#[test]
fn all_that_plays_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let note = note();
    for (name, format, kind, seconds) in [
        ("first.ogg", Format::Ogg, TagType::VorbisComments, 0.756),
        ("first-alac.m4a", Format::M4a, TagType::Mp4Ilst, 0.756),
        ("sweep.aac", Format::Aac, TagType::Id3v2, 6.0),
    ] {
        let path = put(&dir, name, &fs::read(audio(name)).unwrap());
        let bare = read(&path).unwrap();
        assert_eq!((bare.format, bare.problem), (format, None), "{name}");
        let length = bare.duration.unwrap().as_secs_f64();
        assert!((length - seconds).abs() < 0.15, "{name}: {length}");

        let mut tag = Tag::new(kind);
        tag.set_title("歌".into());
        tag.set_artist("甲".into());
        tag.set_album("集".into());
        tag.set_track(4);
        tag.set_comment(note.clone());
        tag.insert_text(ItemKey::ReplayGainTrackGain, "-6.50 dB".into());
        tag.insert_text(ItemKey::ReplayGainTrackPeak, "0.75".into());
        let file: TaggedFile = Probe::open(&path).unwrap().read().unwrap();
        assert_eq!(file.primary_tag_type(), kind, "{name}");
        tag.save_to_path(&path, WriteOptions::new()).unwrap();
        let info = read(&path).unwrap();
        assert_eq!(info.problem, None, "{name}");
        assert_eq!(
            (&*info.tags.title, &*info.tags.album, info.tags.number),
            ("歌", "集", 4),
            "{name}"
        );
        assert_eq!(info.note.as_deref(), Some(&*note), "{name}");
        assert_eq!((info.gain, info.peak), (Some(-6.5), Some(0.75)), "{name}");
    }
}

/// It says that it is half of what it is, and here it even has another name.
#[test]
fn he_aac_is_read_as_what_it_sounds_like() {
    let dir = tempfile::tempdir().unwrap();
    for (name, from, format) in [
        ("a.aac", "he.aac", Format::Aac),
        ("b.mp3", "he.m4a", Format::M4a),
        ("c.aac", "he-v2.aac", Format::Aac),
    ] {
        let info = read(&put(&dir, name, &fs::read(audio(from)).unwrap())).unwrap();
        assert_eq!((info.format, info.problem), (format, None), "{name}");
        assert_eq!(info.sample_rate, 44_100, "{name}");
        assert_eq!(info.quality(), Quality::Standard, "{name}");
        let length = info.duration.unwrap().as_secs_f64();
        assert!((length - 1.65).abs() < 0.2, "{name}: {length}");
    }
}

#[test]
fn a_file_that_does_not_play_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let problem = |name, bytes: &[u8]| read(&put(&dir, name, bytes)).unwrap().problem;
    assert_eq!(problem("a.wma", &[7; 99]), Some(Problem::Unsupported));
    let dolby = fs::read(audio("dolby.mp4")).unwrap();
    assert_eq!(problem("dolby.mp4", &dolby), Some(Problem::Unsupported));
    assert_eq!(problem("a.mid", b"MThd"), Some(Problem::Unsupported));
    assert_eq!(problem("a.mp3", b""), Some(Problem::Damaged));
    assert_eq!(problem("a.flac", b"fLaC\0\0\0"), Some(Problem::Damaged));
    assert!(read(&dir.path().join("none.mp3")).is_err());
}

#[test]
fn any_bytes_can_be_read() {
    let dir = tempfile::tempdir().unwrap();
    let new = dir.path().join("new");
    let note = note();
    let tags = NewTags {
        title: "歌",
        note: Some(&note),
        cover: Some(&[1; 100]),
        ..NewTags::default()
    };
    for good in [testing::mp3(2), testing::flac(9), testing::m4a(9)] {
        let old = put(&dir, "old", &good);
        label(&old, &new, &tags).unwrap();
        let labelled = fs::read(&new).unwrap();
        for _ in 0..200 {
            let mut bytes = labelled.clone();
            for _ in 0..fastrand::usize(1..6) {
                let at = fastrand::usize(..bytes.len().min(1500));
                bytes[at] = fastrand::u8(..);
            }
            bytes.truncate(fastrand::usize(..bytes.len()) * 2);
            let path = put(&dir, "bad", &bytes);
            read(&path).unwrap();
            let _ = cover(&path);
            let _ = label(&path, &new, &tags);
        }
    }
}

#[test]
fn quality_goes_by_the_sound() {
    use Quality::*;

    let quality = |format, (sample_rate, bit_depth), bitrate, noted: Option<u32>| {
        let note = noted.map(|noted| {
            let json = format!(r#"{{"musicId":1,"bitrate":{noted}}}"#);
            let kind = crate::note::NoteKind::Song;
            Note { kind, json }.text().into()
        });
        let info = FileInfo {
            format,
            sample_rate,
            bit_depth,
            bitrate,
            note,
            ..FileInfo::damaged(Path::new(""))
        };
        info.quality()
    };
    let (mp3, flac) = (Format::Mp3, Format::Flac);
    assert_eq!(quality(mp3, (44_100, 0), 320_000, None), ExHigh);
    assert_eq!(quality(mp3, (44_100, 0), 128_000, Some(999_000)), Standard);
    // However little there is to hear.
    assert_eq!(quality(flac, (44_100, 16), 300_000, None), Lossless);
    assert_eq!(quality(flac, (96_000, 24), 1_500_000, None), HiRes);
    assert_eq!(quality(flac, (96_000, 24), 1_500_000, Some(999_000)), HiRes);
    assert_eq!(
        quality(flac, (44_100, 24), 1_500_000, Some(999_000)),
        Lossless
    );
    let master = quality(flac, (192_000, 24), 4_000_000, Some(4_999_000));
    assert_eq!(master, JyMaster);
    // Records from before do not have the rest.
    assert_eq!(quality(flac, (0, 0), 900_000, None), Lossless);
}
