//! What the service has, looked up by its number.

use std::time::Duration;

use lapis_model::{
    AlbumId, ArtistId, Artwork, Block, Catalog, ErrorKind, FileTags, Lyrics, Playability, Quality,
    SongId, Tag,
};
use serde_json::{Value, json};

use super::{
    Bench, block_on,
    server::{Say, Service},
};

pub fn serve(service: &Service) {
    service.on("/api/v6/playlist/detail", |request| {
        assert_eq!(
            request.params["n"], "0",
            "songs are asked for by themselves"
        );
        let playlist = json!({
            "id": 10, "name": "Liked", "userId": 7, "description": "", "tags": null,
            "createTime": 1, "updateTime": 2, "trackCount": 3, "cloudTrackCount": 1,
            "trackIds": [
                {"id": 1, "at": 1000}, {"id": 2, "at": 900}, {"id": 3}, {"id": 4, "at": 700},
            ],
            "tracks": [],
        });
        Say::json(json!({"code": 200, "playlist": playlist, "privileges": []}))
    });
    service.on("/api/playlist/v4/detail", |_| {
        Say::json(json!({"code": 200, "playlist": {
            "id": 12, "name": "Theirs", "userId": 8, "subscribed": null, "tracks": [],
            "trackIds": [{"id": 1, "at": 1}, {"id": 2, "at": 1}],
        }}))
    });
    service.on("/api/v3/song/detail", |request| {
        Say::json(songs(request.params["c"].as_str().expect("text")))
    });
}

/// Songs from 1000 on exist unless their number ends in two zeros; the fourth
/// is a file the catalogue does not know.
fn songs(wanted: &str) -> Value {
    let wanted: Vec<Value> = serde_json::from_str(wanted).expect("a list");
    let ids: Vec<u64> = wanted
        .iter()
        .map(|song| {
            song["id"]
                .as_str()
                .expect("text")
                .parse()
                .expect("a number")
        })
        .collect();
    let songs: Vec<Value> = ids
        .iter()
        .filter(|id| *id % 100 != 0)
        .map(|id| match id {
            4 => json!({"id": 4, "name": null, "ar": [{"id": 0, "name": null}], "al": null,
                        "pc": {"sn": "uploaded", "ar": "me", "fn": "uploaded.mp3"}}),
            _ => json!({"id": id, "name": id.to_string(), "ar": [], "dt": 1}),
        })
        .collect();
    let privileges: Vec<Value> = ids.iter().map(|id| json!({"id": id, "pl": 1})).collect();
    json!({"code": 200, "songs": songs, "privileges": privileges})
}

#[test]
fn a_song_is_read_with_what_the_account_may_do() {
    let bench = Bench::signed_in();
    let songs = json!([
        {"id": 1, "name": "First", "tns": ["Erstes"], "alia": ["1st"], "dt": 61000,
         "ar": [{"id": 5, "name": "A"}],
         "al": {"id": 6, "name": "B", "picUrl": "https://p/1.jpg"}},
        {"id": 2, "name": "Second", "ar": [], "al": {"id": 0, "name": null}, "dt": 1},
        {"id": {"unexpected": true}, "name": "Third"},
    ]);
    let privileges = json!([
        {"id": 2, "st": -200, "pl": 0, "plLevel": "none", "dlLevel": "none"},
        {"id": 1, "fee": 1, "payed": 1, "pl": 320000, "maxBrLevel": "hires",
         "plLevel": "lossless", "dlLevel": "exhigh",
         "freeTrialPrivilege": null},
    ]);
    let answer = json!({"code": 200, "songs": songs, "privileges": privileges});
    bench.service.say("/api/v3/song/detail", Say::json(answer));

    // The third song is unreadable: it is missing, its neighbours are not.
    let ids = [1, 2, 3].map(SongId).to_vec();
    let songs = block_on(bench.api.songs(ids)).expect("songs");
    let [first, second] = &songs[..] else {
        panic!("{} songs", songs.len());
    };
    assert_eq!(&*first.title, "First");
    assert_eq!(first.subtitle.as_deref(), Some("Erstes"));
    assert_eq!(first.duration, Duration::from_millis(61_000));
    assert_eq!(first.access.play, Playability::Playable);
    assert_eq!(first.access.tag, Some(Tag::Vip));
    assert_eq!(first.access.best, Some(Quality::HiRes));
    assert_eq!(first.access.hears, Some(Quality::Lossless));
    assert_eq!(first.access.keeps, Some(Quality::ExHigh));
    assert_eq!((second.access.hears, second.access.keeps), (None, None));
    assert!(matches!(&first.album.artwork, Artwork::Remote(url) if url.ends_with("1.jpg")));
    assert_eq!(
        second.access.play,
        Playability::Blocked(Block::NoCopyright),
        "privileges belong to songs by number"
    );
    assert!(second.access.greyed);
}

#[test]
fn the_same_recording_stands_in_for_a_song_that_is_not_given() {
    let bench = Bench::signed_in();
    let song = |id: u64, kind: i64| {
        let place = json!({"type": kind, "typeDesc": "", "songId": id + 10});
        json!({"id": id, "name": "A", "ar": [], "dt": 1, "noCopyrightRcmd": place})
    };
    let nothing = json!({"id": 4, "name": "A", "ar": [], "dt": 1, "noCopyrightRcmd": null});
    let songs = json!([
        song(1, 1),
        song(2, 1),
        song(3, 3),
        nothing,
        song(5, 1),
        song(6, 1)
    ]);
    let privileges = json!([
        {"id": 1, "st": -200, "pl": 0},
        {"id": 2, "st": -100, "pl": 0},
        {"id": 3, "st": -200, "pl": 0},
        {"id": 4, "st": -200, "pl": 0},
        {"id": 5, "st": 0, "pl": 0, "fee": 4},
        {"id": 6, "st": 0, "pl": 320000},
    ]);
    let answer = json!({"code": 200, "songs": songs, "privileges": privileges});
    bench.service.say("/api/v3/song/detail", Say::json(answer));

    let songs = block_on(bench.api.songs((1..=6).map(SongId).collect())).expect("songs");
    let stand_ins: Vec<_> = songs.iter().map(|song| song.access.stand_in).collect();
    let expected = [Some(SongId(11)), Some(SongId(12)), None, None, None, None];
    assert_eq!(stand_ins, expected, "only for what cannot be paid for");
    let plays = |song: &lapis_model::Song| song.access.play == Playability::Playable;
    let playing: Vec<_> = songs.iter().map(plays).collect();
    assert_eq!(playing, [true, true, false, false, false, true]);
    assert!(!songs[0].access.greyed);
}

#[test]
fn many_songs_come_in_batches_and_in_order() {
    let bench = Bench::signed_in();
    // 1000 and up exist, except the multiples of 100.
    let mut ids: Vec<SongId> = (1001..2101).rev().map(SongId).collect();
    ids.push(SongId(1001));
    let songs = block_on(bench.api.songs(ids.clone())).expect("songs");
    let expected: Vec<SongId> = ids.into_iter().filter(|id| id.0 % 100 != 0).collect();
    let got: Vec<SongId> = songs.iter().map(|song| song.id).collect();
    assert_eq!(got, expected);

    let mut sizes: Vec<usize> = bench
        .service
        .seen()
        .iter()
        .filter(|request| request.path == "/api/v3/song/detail")
        .map(|request| {
            let list = request.params["c"].as_str().expect("text");
            serde_json::from_str::<Vec<Value>>(list)
                .expect("a list")
                .len()
        })
        .collect();
    sizes.sort_unstable();
    assert_eq!(sizes, [100, 500, 500]);

    // A batch of nothing readable does not take the others along.
    bench.service.on("/api/v3/song/detail", |request| {
        let wanted = request.params["c"].as_str().expect("text");
        if wanted.contains(r#""3""#) {
            return Say::json(json!({"code": 200, "songs": [{"name": "?"}]}));
        }
        Say::json(self::songs(wanted))
    });
    let ids: Vec<SongId> = (1001..1501).chain([3]).map(SongId).collect();
    assert_eq!(
        block_on(bench.api.songs(ids)).expect("the others").len(),
        496 - 1
    );
    block_on(bench.api.songs(vec![SongId(3)])).expect_err("nothing at all");

    let sent = bench.service.seen().len();
    assert_eq!(block_on(bench.api.songs(Vec::new())), Ok(Vec::new()));
    assert_eq!(bench.service.seen().len(), sent);
}

#[test]
fn an_album_is_put_together_from_three_answers() {
    let bench = Bench::signed_in();
    let (page, rights, now) = (
        "/api/album/v3/detail",
        "/api/album/privilege",
        "/api/album/detail/dynamic",
    );
    let album = json!({"code": 200, "album": {
        "id": 6, "name": "B", "type": "专辑", "company": 5, "publishTime": "soon",
        "artists": [{"id": 5, "name": "A"}],
    }, "songs": [
        {"id": 1, "name": "One", "cd": "01", "no": 1},
        {"id": 2, "name": "Two", "cd": "02", "no": 1},
    ], "preSellSongIds": []});
    bench.service.say(page, Say::json(album));
    let privileges = json!([{"id": 2, "st": -200}, {"id": 1, "pl": 320000}]);
    bench
        .service
        .say(rights, Say::json(json!({"code": 200, "data": privileges})));
    let stats = json!({"code": 200, "isSub": true, "subCount": 3, "shareCount": 4});
    bench.service.say(now, Say::json(stats));

    let album = block_on(bench.api.album(AlbumId(6))).expect("an album");
    assert_eq!(&*album.summary.title, "B");
    assert_eq!((album.company, album.summary.released_at), (None, None));
    assert_eq!(album.songs.len(), 2);
    assert_eq!(album.songs[0].access.play, Playability::Playable);
    assert_eq!(
        album.songs[1].access.play,
        Playability::Blocked(Block::NoCopyright)
    );
    assert_eq!((album.songs[1].disc, album.songs[1].number), (2, 1));
    assert_eq!((album.unreleased, album.bought), (0, None));
    let stats = album.stats.expect("numbers");
    assert!(stats.saved);
    assert_eq!(
        (stats.save_count, stats.share_count, stats.comment_count),
        (3, 4, 0)
    );
    for path in [page, rights, now] {
        assert_eq!(bench.service.last(path).params["id"], "6", "{path}");
    }
    assert!(bench.service.last(page).params["cache_key"].is_string());

    // The page can do without the other two, but they cannot do without it.
    bench.service.say(rights, Say::json(json!({"code": 500})));
    bench.service.say(now, Say::json(json!({"code": 500})));
    let album = block_on(bench.api.album(AlbumId(6))).expect("an album");
    assert!(album.stats.is_none() && album.songs.len() == 2);
    bench.service.say(page, Say::json(json!({"code": 404})));
    let error = block_on(bench.api.album(AlbumId(6))).expect_err("gone");
    assert_eq!(error.kind, ErrorKind::NotFound);
}

#[test]
fn an_artist_is_followed_when_the_latest_answer_says_so() {
    let bench = Bench::signed_in();
    let page = "/api/artist/v3/detail";
    let now = "/api/artist/detail/dynamic";
    let rights = "/api/song/enhance/privilege";
    let artist = json!({"id": 5, "name": "A", "followed": false, "musicSize": 2});
    let songs = json!([{"id": 1, "name": "One"}, {"id": 2, "name": "Two"}]);
    bench.service.say(
        page,
        Say::json(json!({"code": 200, "artist": artist, "hotSongs": songs})),
    );
    bench
        .service
        .say(now, Say::json(json!({"code": 200, "followed": true})));
    bench.service.say(
        rights,
        Say::json(json!({"code": 200, "data": [{"id": 1, "st": -200}]})),
    );
    let read = block_on(bench.api.artist(ArtistId(5))).expect("an artist");
    assert!(read.followed);
    assert_eq!((read.song_count, read.top_songs.len()), (2, 2));
    assert!(read.top_songs[0].access.greyed);
    let asked = bench.service.last(page);
    assert_eq!(
        (&asked.params["id"], &asked.params["top"]),
        (&json!("5"), &json!("50"))
    );
    assert_eq!(
        bench.service.last(rights).business(),
        json!({"ids": r#"["1","2"]"#})
    );

    let sent = bench.service.count(rights);
    bench.service.say(now, Say::json(json!({"code": 200})));
    bench
        .service
        .say(page, Say::json(json!({"code": 200, "artist": artist})));
    let read = block_on(bench.api.artist(ArtistId(5))).expect("an artist");
    assert!(!read.followed && read.top_songs.is_empty());
    assert_eq!(bench.service.count(rights), sent);
}

#[test]
fn what_an_artist_made_comes_in_pieces() {
    let bench = Bench::new();
    let songs = "/api/v2/artist/songs";
    let song = json!({"id": 1, "name": "One", "artists": [{"id": 5, "name": "A"}],
        "album": {"id": 6, "name": "B", "publishTime": 1000}, "privilege": {"id": 1, "pl": 1}});
    bench.service.say(
        songs,
        Say::json(json!({"code": 200, "songs": [song, {"id": null}], "more": true, "total": 3})),
    );
    let first = block_on(bench.api.artist_songs(ArtistId(5), None)).expect("songs");
    assert_eq!((first.items.len(), first.total), (1, Some(3)));
    assert_eq!(first.items[0].released_at, Some(1000));
    assert_eq!(
        bench.service.last(songs).business(),
        json!({"id": "5", "limit": "100", "offset": "0"})
    );
    bench
        .service
        .say(songs, Say::json(json!({"code": 200, "songs": [song]})));
    let second = block_on(bench.api.artist_songs(ArtistId(5), first.next)).expect("songs");
    assert_eq!(bench.service.last(songs).params["offset"], "2");
    assert!(second.next.is_none());

    let albums = "/api/artist/albums/5";
    let reply = json!({"code": 200, "artist": {"id": 5, "albumSize": 30}, "more": true,
        "hotAlbums": [{"id": 6, "name": "B", "type": "EP", "publishTime": 1000}]});
    bench.service.say(albums, Say::json(reply));
    let page = block_on(bench.api.artist_albums(ArtistId(5), None)).expect("albums");
    assert_eq!((&*page.items[0].title, page.total), ("B", Some(30)));
    assert_eq!(
        bench.service.last(albums).business(),
        json!({"limit": "20", "offset": "0"})
    );
    block_on(bench.api.artist_albums(ArtistId(5), page.next)).expect("albums");
    assert_eq!(bench.service.last(albums).params["offset"], "1");

    bench.service.say(albums, Say::json(json!({"code": 500})));
    let error = block_on(bench.api.artist_albums(ArtistId(5), None)).expect_err("broken");
    assert!(error.detail.contains("/api/artist/albums/*"), "{error}");
}

#[test]
fn lyrics_are_asked_for_whole() {
    let bench = Bench::new();
    let path = "/api/song/lyric/v1";
    let text = "{\"t\":0,\"c\":[]}\n[00:01.00]One\n";
    let reply = json!({"code": 200, "lrc": {"version": 3, "lyric": text}, "tlyric": 7});
    bench.service.say(path, Say::json(reply));
    let Ok(Lyrics::Written(sheet)) = block_on(bench.api.lyrics(SongId(1))) else {
        panic!("no lyrics");
    };
    assert_eq!(&*sheet.lines[0].text, "One");
    assert_eq!(
        bench.service.last(path).business(),
        json!({"id": "1", "lv": "-1", "tv": "-1", "rv": "-1", "yv": "-1"})
    );
    let raw = block_on(bench.api.lyric_text(SongId(1))).expect("an answer");
    assert_eq!(raw.as_deref(), Some(text));

    bench.service.say(path, Say::json(json!({"code": 200})));
    assert_eq!(block_on(bench.api.lyrics(SongId(1))), Ok(Lyrics::Missing));
    assert_eq!(block_on(bench.api.lyric_text(SongId(1))), Ok(None));
    bench.service.say(path, Say::json(json!({"code": 400})));
    let error = block_on(bench.api.lyrics(SongId(1))).expect_err("refused");
    assert_eq!(error.kind, ErrorKind::Server);
}

#[test]
fn files_get_their_songs_by_place() {
    let bench = Bench::new();
    let path = "/api/search/match/new";
    // Knows the files whose title is a number, by that number, last one first.
    bench.service.on(path, |request| {
        let files = request.params["songs"].as_str().expect("text");
        let files: Vec<Value> = serde_json::from_str(files).expect("a list");
        let (mut ids, mut songs) = (Vec::new(), Vec::new());
        for file in files.iter().rev() {
            let title = file["title"].as_str().expect("a title");
            let song = match title.parse::<u64>() {
                Ok(id) => json!({"id": id, "name": title}),
                Err(_) if title == "episode" => json!({"id": 1002, "djProgramId": 9}),
                Err(_) => continue,
            };
            ids.push(file["persistId"].clone());
            songs.push(song);
        }
        Say::json(json!({"code": 200, "result": {"ids": ids, "songs": songs}}))
    });
    let file = |title: &str| FileTags {
        title: title.into(),
        duration: Duration::from_secs(61),
        ..FileTags::default()
    };
    let mut files = vec![file("1001"), file("unknown"), file(""), file("episode")];
    files.extend((1010..1060).map(|id| file(&id.to_string())));
    let songs = block_on(bench.api.identify(files)).expect("an answer");
    let ids: Vec<Option<u64>> = songs
        .iter()
        .map(|song| song.as_ref().map(|song| song.id.0))
        .collect();
    assert_eq!(ids[..4], [Some(1001), None, None, None]);
    assert!(ids[4..].iter().copied().eq((1010..1060).map(Some)));
    assert_eq!(bench.service.count(path), 2);

    let sent = bench.service.seen().len();
    let none = block_on(bench.api.identify(vec![file(" ")])).expect("an answer");
    assert_eq!(none, [None]);
    assert_eq!(bench.service.seen().len(), sent);

    bench.service.say(path, Say::json(json!({"code": 500})));
    block_on(bench.api.identify(vec![file("1001")])).expect_err("nobody knows");
}

#[test]
fn an_album_can_be_sold_before_all_of_it_is_out() {
    let bench = Bench::signed_in();
    let songs = [1, 2, 3].map(|id| json!({"id": id, "name": "S"}));
    let album = json!({"code": 200, "album": {"id": 6, "name": "B"}, "songs": songs,
        "preSellSongIds": [2, 3]});
    bench.service.say("/api/album/v3/detail", Say::json(album));
    let ask = |payed: i64| {
        let rights = json!([{"id": 1, "fee": 4, "payed": payed, "pl": 320000},
            {"id": 2, "fee": 4, "payed": payed, "st": -200}, {"id": 3, "fee": 4, "pl": 320000}]);
        let reply = json!({"code": 200, "data": rights});
        bench.service.say("/api/album/privilege", Say::json(reply));
        block_on(bench.api.album(AlbumId(6))).expect("an album")
    };
    let album = ask(0);
    assert_eq!((album.unreleased, album.bought), (2, Some(false)));
    let play: Vec<_> = album.songs.iter().map(|song| song.access.play).collect();
    let blocked = Playability::Blocked(Block::Unreleased);
    assert_eq!(
        play,
        [Playability::Playable, blocked, Playability::Playable]
    );
    assert_eq!(ask(4).bought, Some(true));
}
