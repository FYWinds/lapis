use std::fs;

use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;

use super::*;
use crate::{
    tags,
    testing::{self, m4a, song, unhex},
};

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
        ..NewTags::default()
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

// Additional tags.

const LYRICS: &str = "{\"t\":0,\"c\":[{\"tx\":\"作词: \"},{\"tx\":\"甲\"}]}\n\
    {\"t\":1,\"c\":[{\"tx\":\"作曲: \"},{\"tx\":\"乙\"},{\"tx\":\"/\"},{\"tx\":\"丙\"}]}\n\
    {\"t\":2,\"c\":[{\"tx\":\"编曲: \"},{\"tx\":\"丁\"}]}\n\
    [00:01.00]一\n[00:02.00]二";

fn extra() -> ExtraTags {
    let mut extra = ExtraTags::default();
    let mut song = song(1, "歌");
    // Midnight in China.
    song.released_at = Some(1_588_262_400_000);
    song.disc = 2;
    extra.set_song(&song);
    extra.set_album_artists(&[song.artists[0].clone(), song.artists[0].clone()]);
    extra.set_loudness(-8.5, Some(0.987_654_3));
    extra.set_lyric_text(LYRICS);
    extra
}

/// What other programs read from a file with [`extra`].
fn wanted() -> Vec<(&'static str, &'static str)> {
    vec![
        ("album artist", "歌手/歌手"),
        ("date", "2020-05-01"),
        ("disc", "2"),
        ("gain", "-8.50 dB"),
        ("peak", "0.987654"),
        ("lyrics", "[00:01.00]一\n[00:02.00]二"),
        ("composer", "乙/丙"),
        ("lyricist", "甲"),
        ("arranger", "丁"),
    ]
}

/// Reads these tags with the parser, which knows nothing of the code here.
fn read_back(path: &Path) -> Vec<(&'static str, String)> {
    use lofty::{file::TaggedFileExt, tag::ItemKey::*};
    // The audio in the vectors cannot be played.
    let options = ParseOptions::new().read_properties(false).to_owned();
    let file = lofty::probe::Probe::open(path).unwrap().options(options);
    let file = file.read().unwrap();
    let tag = file.primary_tag().unwrap();
    // The parser has no key for it in some formats.
    let mut again = File::open(path).unwrap();
    let arranger = if path.extension().unwrap() == "m4a" {
        let atom = AtomIdent::Freeform {
            mean: "com.apple.iTunes".into(),
            name: "ARRANGER".into(),
        };
        let file = Mp4File::read_from(&mut again, options).unwrap();
        let tag = file.ilst().unwrap();
        tag.get(&atom).and_then(|atom| match atom.data().next()? {
            AtomData::UTF8(name) => Some(name.clone()),
            _ => None,
        })
    } else {
        let file = MpegFile::read_from(&mut again, options).ok();
        file.and_then(|file| Some(file.id3v2()?.get_user_text("ARRANGER")?.to_owned()))
    };
    let mut texts: Vec<_> = [
        ("album artist", AlbumArtist),
        ("date", RecordingDate),
        ("disc", DiscNumber),
        ("gain", ReplayGainTrackGain),
        ("peak", ReplayGainTrackPeak),
        ("lyrics", UnsyncLyrics),
        ("composer", Composer),
        ("lyricist", Lyricist),
        ("arranger", Arranger),
    ]
    .into_iter()
    .filter_map(|(name, key)| Some((name, tag.get_string(key)?.to_owned())))
    .collect();
    if !texts.iter().any(|(name, _)| *name == "lyrics")
        && let Some(text) = tag.get_string(Lyrics)
    {
        texts.insert(5, ("lyrics", text.to_owned()));
    }
    texts.extend(arranger.map(|name| ("arranger", name)));
    texts
}

struct Bench(tempfile::TempDir);

impl Bench {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn put(&self, name: &str, bytes: &[u8]) -> File {
        let path = self.0.path().join(name);
        fs::write(&path, bytes).unwrap();
        File::open(path).unwrap()
    }

    fn path(&self, name: &str) -> std::path::PathBuf {
        self.0.path().join(name)
    }

    /// Fills the gaps of a file and returns the new one.
    fn fill(&self, from: &File, name: &str, extra: &ExtraTags) -> Result<File, LabelError> {
        let gaps = extra.gaps(&extras_of(from)?.unwrap());
        let mut options = File::options();
        let options = options.read(true).write(true).create(true).truncate(true);
        let to = options.open(self.path(name)).unwrap();
        fill(from, &to, &gaps)?;
        Ok(to)
    }
}

fn whole(file: &File) -> Vec<u8> {
    let mut bytes = vec![0; file.metadata().unwrap().len() as usize];
    read_full(file, 0, &mut bytes).unwrap();
    bytes
}

fn sounds(file: &File) -> Vec<Vec<u8>> {
    let part = |part: Range<u64>| {
        let mut bytes = vec![0; (part.end - part.start) as usize];
        read_full(file, part.start, &mut bytes).unwrap();
        bytes
    };
    sound_of(file).unwrap().into_iter().map(part).collect()
}

/// A file as the official client writes it.
fn official(vectors: &Value, name: &str) -> Vec<u8> {
    let bare = match name {
        "a.mp3" => testing::mp3(2),
        "a.flac" => testing::flac(2),
        "a.m4a" => m4a(),
        _ => testing::audio("first.m4a"),
    };
    let cover = bytes(&vectors["cover"]);
    let tags = NewTags {
        note: Some(text(&vectors["mp3"]["comment"])),
        cover: Some(&cover),
        ..new_tags(vectors)
    };
    labelled(&bare, &tags)
}

/// The tags of a file as bytes, without any padding.
fn raw_tags(file: &File) -> Vec<Vec<u8>> {
    match sniff(file).unwrap().unwrap() {
        Format::Mp3 => {
            let tag = Id3Tag::read(file).unwrap();
            let frames = id3_frames(&tag.frames, tag.version).into_iter();
            let bytes = |frame: Id3Frame| [&frame.id[..], &frame.flags, &frame.data].concat();
            frames.map(bytes).collect()
        }
        Format::Flac => {
            let head = FlacHead::read(file).unwrap();
            let (comments, others): (Vec<_>, Vec<_>) = head
                .blocks
                .into_iter()
                .partition(|(kind, _)| *kind == COMMENTS);
            let list = Comments::parse(&comments[0].1).unwrap().list;
            let list = list
                .into_iter()
                .map(|(name, value)| [name, b"=", value].concat());
            others
                .into_iter()
                .map(|(_, data)| data)
                .chain(list)
                .collect()
        }
        _ => mp4::raw_tags(file),
    }
}

const NAMES: [&str; 4] = ["a.mp3", "a.flac", "a.m4a", "b.m4a"];

#[test]
fn additional_tags_follow_the_official_ones() {
    let vectors = vectors();
    let cover = bytes(&vectors["cover"]);
    let bench = Bench::new();
    let mut extra = extra();
    for name in NAMES {
        let bare = match name {
            "a.mp3" => unhex(text(&vectors["mp3"]["audio"])),
            "a.flac" => bare_flac(&bytes(&vectors["flac"]["file"])),
            "a.m4a" => m4a(),
            _ => testing::audio("first.m4a"),
        };
        let note = if name == "a.flac" { "flac" } else { "mp3" };
        let tags = NewTags {
            note: Some(text(&vectors[note]["comment"])),
            cover: Some(&cover),
            ..new_tags(&vectors)
        };
        let old = bench.put("old", &labelled(&bare, &tags));
        let with_extra = NewTags {
            extra: Some(&extra),
            ..tags
        };
        let new = bench.put(name, &labelled(&bare, &with_extra));
        let (before, after) = (raw_tags(&old), raw_tags(&new));
        assert_eq!(after[..before.len()], before, "{name}");
        assert_eq!(sounds(&new), sounds(&old), "{name}");
        // MP3 files have the disc from the service.
        let mut wanted = wanted();
        if name == "a.mp3" {
            wanted[2].1 = text(&vectors["tags"]["disc"]);
        }
        let read = read_back(&bench.path(name));
        let read: Vec<_> = read.iter().map(|(name, text)| (*name, &**text)).collect();
        assert_eq!(read, wanted, "{name}");
        // MP3 files need two frames for the date.
        assert_eq!(after.len() - before.len(), 9, "{name}");
    }

    // Unknown values are not written.
    extra = ExtraTags::default();
    for name in NAMES {
        let old = official(&vectors, name);
        let tags = NewTags {
            extra: Some(&extra),
            ..NewTags::default()
        };
        assert_eq!(
            raw_tags(&bench.put("new", &labelled(&old, &tags))),
            raw_tags(&bench.put("old", &old))
        );
    }
}

#[test]
fn only_gaps_are_filled() {
    let vectors = vectors();
    let bench = Bench::new();
    for name in NAMES {
        let old = bench.put("old", &official(&vectors, name));
        let mut some = ExtraTags::default();
        some.set_loudness(-1.0, None);
        some.set_lyric_text("[00:01.00]other");
        let some = bench.fill(&old, "some", &some).unwrap();
        let all = bench.fill(&some, name, &extra()).unwrap();
        let (before, after) = (raw_tags(&some), raw_tags(&all));
        assert_eq!(after[..before.len()], before, "{name}");
        assert_eq!(sounds(&all), sounds(&old), "{name}");
        let read = read_back(&bench.path(name));
        let of = |wanted| read.iter().find(|(name, _)| *name == wanted);
        assert_eq!(of("gain").unwrap().1, "-1.00 dB", "{name}");
        // The peak could belong to another recording than the gain.
        assert_eq!(of("peak"), None, "{name}");
        assert_eq!(of("lyrics").unwrap().1, "[00:01.00]other", "{name}");
        assert_eq!(of("composer").unwrap().1, "乙/丙", "{name}");

        // Nothing is left to do.
        let gaps = extra().gaps(&extras_of(&all).unwrap().unwrap());
        assert_eq!(gaps, [], "{name}");
        let info = tags::read(&bench.path(name)).unwrap();
        assert_eq!(
            (info.gain, &*info.tags.album_artist),
            (Some(-1.0), "歌手/歌手")
        );
        assert_eq!(&*info.tags.title, text(&vectors["tags"]["title"]));
        assert!(info.note.is_some(), "{name}");
    }
}

#[test]
fn tags_that_are_not_understood_stay() {
    let bench = Bench::new();
    let sound = testing::mp3(2);
    let id3 = |version: u8, flags: u8, frames: &[u8]| {
        let size = id3_size(frames.len() as u32 + 20).unwrap();
        [
            &[b'I', b'D', b'3', version, 0, flags],
            &size[..],
            frames,
            &[0; 20],
            &sound,
        ]
        .concat()
    };
    // A frame longer than 127 bytes, whose size is written differently in ID3v2.4.
    let mut long = b"PRIV".to_vec();
    long.extend(id3_size(200).unwrap());
    long.extend([0x40, 1]);
    long.extend([7; 200]);
    let old = bench.put("old", &id3(4, 0, &long));
    let new = bench.fill(&old, "a.mp3", &extra()).unwrap();
    assert_eq!(whole(&new)[10..10 + long.len()], long);
    assert_eq!(sounds(&new), std::slice::from_ref(&sound));
    let read = read_back(&bench.path("a.mp3"));
    let read: Vec<_> = read.iter().map(|(name, text)| (*name, &**text)).collect();
    assert_eq!(read, wanted());

    // M4A data that the official client took for an MP3 file.
    let old = bench.put("old", &[&id3(3, 0, b"")[..30], &m4a()].concat());
    let new = bench.fill(&old, "a.mp3", &extra()).unwrap();
    assert_eq!(sounds(&new), [m4a()]);
    let info = tags::read(&bench.path("a.mp3")).unwrap();
    assert_eq!((info.format, info.gain), (Format::M4a, Some(-8.5)));

    // Something would be lost.
    for damaged in [
        id3(4, 0x80, &long),
        id3(3, 0, b"TIT2\0\0\xFF\xFF\0\0??"),
        id3(2, 0, b""),
    ] {
        assert!(extras_of(&bench.put("old", &damaged)).is_err());
    }
}

#[test]
fn audio_is_not_moved_away_from_unknown_offsets() {
    let mut file = testing::m4a();
    let place = testing::find(&file, b"stco");
    file[place..place + 4].copy_from_slice(b"what");
    let bench = Bench::new();
    let from = bench.put("a.m4a", &file);
    assert!(bench.fill(&from, "b.m4a", &extra()).is_err());
}
