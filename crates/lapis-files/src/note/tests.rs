use lapis_model::Access;

use super::*;

#[test]
fn a_note_is_read_and_written_the_same() {
    let vectors: Value = serde_json::from_str(include_str!("../../testdata/ncm.json")).unwrap();
    let [song, episode] = [0, 1].map(|at| {
        let vector = &vectors["notes"][at];
        let text = vector["comment"].as_str().unwrap();
        let note = Note::parse(text).unwrap();
        assert_eq!(note.json, vector["json"].as_str().unwrap());
        assert_eq!(note.text(), text);
        // One that was cut off is none.
        for length in 0..text.len() {
            assert_eq!(Note::parse(&text[..length]), None, "{length}");
        }
        note
    });
    assert_eq!(song.song().unwrap().id, SongId(1000001));
    assert_eq!((episode.song(), song.episode()), (None, None));
    let episode = episode.episode().unwrap();
    assert_eq!((episode.id, &*episode.title), (EpisodeId(5000001), "节目"));
    assert_eq!(episode.host.unwrap().id, UserId(6000001));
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
    for (file, format, quality, fee) in [
        ("mp3", "mp3", Quality::ExHigh, 0),
        ("ncm", "flac", Quality::Lossless, 1),
    ] {
        let label = Label {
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
        let note = Note::of_song(&song, &label, &facts, file == "ncm");
        assert_eq!(note.json, vectors[file]["json"].as_str().unwrap());
        assert_eq!(note.text(), vectors[file]["comment"].as_str().unwrap());
        let noted = note.song().unwrap();
        assert_eq!((&noted.artists, &noted.album), (&song.artists, &song.album));
        assert_eq!(noted.duration, song.duration);
    }
}
