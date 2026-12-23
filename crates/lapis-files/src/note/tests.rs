use lapis_model::{Access, EpisodeId, PodcastId, PodcastRef, UserId, UserRef};

use super::*;

fn vectors() -> Value {
    let vectors: Value = serde_json::from_str(include_str!("../../testdata/ncm.json")).unwrap();
    vectors["notes"].clone()
}

#[test]
fn a_note_is_read_and_written_the_same() {
    for vector in vectors().as_array().unwrap() {
        let text = vector["comment"].as_str().unwrap();
        let note = Note::parse(text).unwrap();
        assert_eq!(note.json, vector["json"].as_str().unwrap());
        assert_eq!(note.kind == NoteKind::Episode, vector["kind"] == "dj");
        assert_eq!(note.text(), text);
    }
}

fn artist(id: u64, name: &str) -> ArtistRef {
    ArtistRef {
        id: ArtistId::nonzero(id),
        name: name.into(),
    }
}

#[test]
fn a_note_has_the_fields_of_the_service_in_its_order() {
    let song = Song {
        id: SongId(1000001),
        title: "合成样本 ".into(),
        subtitle: None,
        artists: [artist(2000001, "甲"), artist(2000002, "Beta")].into(),
        album: AlbumRef {
            id: Some(AlbumId(3000001)),
            name: "Synthetic Album".into(),
            artwork: Artwork::Remote("http://p1.music.126.net/x/4000001.jpg".into()),
        },
        duration: Duration::from_millis(1234),
        disc: 1,
        number: 3,
        released_at: None,
        in_cloud: false,
        loudness: None,
        access: Access::FREE,
    };
    let vectors: Value = serde_json::from_str(include_str!("../../testdata/tags.json")).unwrap();
    let files = [
        ("mp3", "mp3", Quality::ExHigh, 0),
        ("flac", "flac", Quality::Lossless, 0),
        ("ncm", "flac", Quality::Lossless, 1),
    ];
    for (file, format, quality, fee) in files {
        let sealed = file == "ncm";
        let label = Label {
            sealed,
            artwork: 4000001,
            fee,
            flag: 4,
            ..Label::default()
        };
        let facts = FileFacts {
            bitrate: nominal_bitrate(quality),
            md5: "00112233445566778899aabbccddeeff",
            format,
            gain: Some(-1.5),
        };
        let note = Note::of_song(&song, &label, &facts, sealed);
        assert_eq!(note.json, vectors[file]["json"].as_str().unwrap());
        assert_eq!(note.text(), vectors[file]["comment"].as_str().unwrap());

        let noted = note.song().unwrap();
        assert_eq!((noted.id, &*noted.title), (song.id, "合成样本"));
        assert_eq!((&noted.artists, &noted.album), (&song.artists, &song.album));
        assert_eq!(noted.duration, song.duration);
        // Whole numbers have no fraction.
        let flat = Note::of_song(
            &song,
            &label,
            &FileFacts {
                gain: None,
                ..facts
            },
            false,
        );
        assert!(flat.json.ends_with("\"volumeDelta\":0}"), "{}", flat.json);
    }
}

#[test]
fn old_notes_have_numbers_and_fewer_fields() {
    let note = Note {
        kind: NoteKind::Song,
        json: r#"{"musicId":7,"musicName":"a","artist":[["b",8],["c"]],"album":"d"}"#.into(),
    };
    let song = note.song().unwrap();
    assert_eq!(song.id, SongId(7));
    assert_eq!(*song.artists, [artist(8, "b"), artist(0, "c")]);
    assert_eq!(song.album.artwork, Artwork::None);
    assert_eq!(song.duration, Duration::ZERO);
}

#[test]
fn a_changed_note_is_none() {
    let vectors = vectors();
    let text = vectors[0]["comment"].as_str().unwrap();
    assert_eq!(Note::parse("a comment of the user"), None);
    for length in 0..text.len() {
        assert_eq!(Note::parse(&text[..length]), None, "{length}");
    }
    for _ in 0..500 {
        let mut bytes = text.as_bytes().to_vec();
        let at = fastrand::usize(..bytes.len());
        bytes[at] = fastrand::alphanumeric() as u8;
        // It may still be one, but reading it must not fail badly.
        if let Some(note) = Note::parse(std::str::from_utf8(&bytes).unwrap()) {
            note.song();
        }
    }
}

#[test]
fn an_episode_has_a_note_too() {
    let episode = Episode {
        id: EpisodeId(5),
        title: "节目".into(),
        artwork: Artwork::None,
        podcast: PodcastRef {
            id: PodcastId(6),
            title: "播客".into(),
            artwork: Artwork::None,
        },
        host: Some(UserRef {
            id: UserId(7),
            name: "主播".into(),
            avatar: Artwork::None,
        }),
        play_count: 0,
        mark: None,
        number: Some(3),
        published_at: Some(1_700_000_000_000),
        duration: Duration::from_secs(60),
        description: None,
        songs: Vec::new(),
    };
    let facts = FileFacts {
        bitrate: 128_000,
        md5: "00",
        format: "mp3",
        gain: None,
    };
    let more = EpisodeLabel {
        sound: SongId(8),
        brand: "牌子".into(),
        serial: 4,
        podcast_description: "说明".into(),
        category: 9,
        category_name: "分类".into(),
        podcast_fee: 0,
        podcast_fee_scope: 1,
    };
    let note = Note::of_episode(&episode, &Label::default(), &more, &facts);
    let back = Note::parse(&note.text()).unwrap();
    assert_eq!(back, note);
    assert_eq!(back.song(), None);
    let json: Value = serde_json::from_str(&back.json).unwrap();
    assert_eq!(json["programId"], "5");
    assert_eq!(json["djName"], "主播");
    assert_eq!(json["radioName"], "播客");
    assert_eq!(json["mainMusic"]["musicId"], "8");
}
