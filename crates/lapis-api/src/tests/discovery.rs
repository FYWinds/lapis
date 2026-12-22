//! What the service suggests.

use std::time::Duration;

use lapis_model::{
    AlbumId, ArtistId, Artwork, Discovery, DislikeAbout, DislikeReason, EpisodeId, ErrorKind,
    FeatureTarget, HomeContent, HomeKind, HomeSection, LastRank, MetIn, PlaylistId, PlaylistKind,
    PodcastId, PodcastRef, Recommendations, SongId, Tag,
};
use serde_json::{Value, json};

use super::{
    Bench, block_on,
    server::{Say, Seen, Service},
};

const HOME: &str = "/api/homepage/block/page";
const TODAY: &str = "/api/pc/daily/rcmd/block";

pub fn serve(service: &Service) {
    service.on(HOME, |request| {
        let blocks: Vec<Value> = wanted(request)
            .iter()
            .filter_map(|code| block(code))
            .collect();
        Say::json(json!({"code": 200, "data": {"blocks": blocks, "hasMore": false}}))
    });
}

fn section_request(bench: &Bench) -> Seen {
    let mut seen = bench.service.seen().into_iter();
    seen.find(|request| request.path == HOME)
        .expect("a request")
}

/// Which blocks a request asks for.
fn wanted(request: &Seen) -> Vec<String> {
    let cursor = request.params["cursor"].as_str().expect("text");
    let cursor: Value = serde_json::from_str(cursor).expect("a place");
    let codes = cursor["blockCodeOrderList"].as_array().expect("a list");
    let codes = codes
        .iter()
        .map(|code| code.as_str().expect("text").to_owned());
    codes.collect()
}

fn title(text: &str) -> Value {
    json!({"title": text})
}

fn block(code: &str) -> Option<Value> {
    let song = |id: u64, name: &str| {
        json!({"resourceType": "song", "resourceId": id.to_string(), "resourceExtInfo": {
            "songData": {"id": id, "name": name, "artists": [{"id": 5, "name": "A"}],
                         "album": {"id": 6, "name": "B"}, "duration": 1000},
            "songPrivilege": {"id": id, "fee": 1, "pl": 1},
        }})
    };
    let look = json!({"mainTitle": title("Named"), "image": {"imageUrl": "p"}});
    let creatives = match code {
        "HOMEPAGE_BLOCK_PLAYLIST_RCMD" => json!([
            {"creativeType": "list", "resources": [
                {"resourceType": "list", "resourceId": "21", "uiElement": look,
                 "resourceExtInfo": {"playCount": 9}}]},
            {"creativeType": "list", "resources": [
                {"resourceType": "list", "resourceId": null, "uiElement": look}]},
            {"creativeType": "new", "resources": [{"resourceType": "game", "resourceId": "x"}]},
            {"creativeType": "new", "resources": null},
        ]),
        "HOMEPAGE_BLOCK_STYLE_RCMD" => json!([
            {"resources": [song(1, "One"), {"resourceType": "song", "resourceExtInfo": "?"}]},
            {"resources": [song(2, "Two")]},
        ]),
        "HOMEPAGE_BLOCK_NEW_ALBUM_NEW_SONG" => json!([
            {"resources": [song(1, "One")]},
            {"resources": [
                {"resourceType": "digitalEntrance", "resourceId": null, "resourceExtInfo": null},
                {"resourceType": "album", "resourceId": "31", "uiElement": look,
                 "resourceExtInfo": {"artists": [{"id": 5, "name": "A"}]}},
                {"resourceType": "digitalAlbum", "resourceId": "32", "uiElement": look}]},
        ]),
        "HOMEPAGE_MUSIC_PODCAST_RCMD_BLOCK" => json!([{"resources": [
            {"resourceType": "voice", "resourceId": "41", "resourceExtInfo": {
                "djProgram": {"id": 41, "name": "Talk", "serialNum": -5,
                              "radio": {"id": 4, "name": "Show"}},
                "songDatas": [{"id": 1, "name": "One", "artists": [], "album": null}]}},
        ]}]),
        "HOMEPAGE_BLOCK_RED_SIMILAR_SONG" => json!("something else"),
        _ => return None,
    };
    Some(json!({
        "blockCode": code,
        "uiElement": {"mainTitle": title(""), "subTitle": title("Heading")},
        "creatives": creatives,
    }))
}

fn ids(songs: &[lapis_model::Song]) -> Vec<u64> {
    songs.iter().map(|song| song.id.0).collect()
}

#[test]
fn sections_have_what_this_client_knows() {
    let bench = Bench::new();
    let section = |kind| -> HomeSection {
        let section = block_on(bench.api.home_section(kind)).expect("an answer");
        section.expect("a section")
    };

    let playlists = section(HomeKind::Playlists);
    assert_eq!(&*playlists.title, "Heading");
    let HomeContent::Playlists(cards) = playlists.content else {
        panic!("not playlists");
    };
    assert_eq!(cards.len(), 1);
    assert_eq!((cards[0].id, cards[0].play_count), (PlaylistId(21), 9));
    assert_eq!(cards[0].artwork, Artwork::Remote("p".into()));

    let HomeContent::Songs(songs) = section(HomeKind::StyleSongs).content else {
        panic!("not songs");
    };
    assert_eq!(ids(&songs), [1, 2]);
    assert_eq!(songs[0].access.tag, Some(Tag::Vip));

    let HomeContent::Releases { songs, albums } = section(HomeKind::NewReleases).content else {
        panic!("not releases");
    };
    assert_eq!(ids(&songs), [1]);
    let numbers: Vec<AlbumId> = albums.iter().map(|album| album.id).collect();
    assert_eq!(numbers, [31, 32].map(AlbumId));
    assert_eq!(albums[0].artists[0].id, Some(ArtistId(5)));

    let HomeContent::Episodes(episodes) = section(HomeKind::MusicEpisodes).content else {
        panic!("not episodes");
    };
    assert_eq!((&*episodes[0].title, episodes[0].number), ("Talk", None));
    assert_eq!(ids(&episodes[0].songs), [1]);

    // The service has none.
    assert_eq!(
        block_on(bench.api.home_section(HomeKind::MemberSongs)),
        Ok(None)
    );
}

#[test]
fn a_section_is_asked_for_by_its_name() {
    let bench = Bench::new();
    block_on(bench.api.home_section(HomeKind::Playlists)).expect("an answer");
    assert_eq!(
        section_request(&bench).business(),
        json!({
            "cursor": r#"{"offset":0,"blockCodeOrderList":["HOMEPAGE_BLOCK_PLAYLIST_RCMD"]}"#,
            "extInfo": r#"{"abInfo":{}}"#,
            "newStyle": "true",
        })
    );

    bench.service.say(HOME, Say::json(json!({"code": 500})));
    let error = block_on(bench.api.home_section(HomeKind::Playlists)).expect_err("a refusal");
    assert_eq!(error.kind, ErrorKind::Server);
}

#[test]
fn sections_wanted_together_come_together_and_fail_apart() {
    // Time for a busy machine to ask for all of them.
    let bench = Bench::tuned(|tuning| tuning.gathering = Duration::from_secs(1));
    let good = bench.api.home_section(HomeKind::Playlists);
    let bad = bench.api.home_section(HomeKind::SimilarSongs);
    let missing = bench.api.home_section(HomeKind::MemberSongs);
    // Giving one up does not take the others along.
    drop(bench.api.home_section(HomeKind::StyleSongs));
    assert!(block_on(good).expect("an answer").is_some());
    let error = block_on(bad).expect_err("unreadable");
    assert_eq!(error.kind, ErrorKind::Protocol);
    assert_eq!(block_on(missing), Ok(None));
    assert_eq!(bench.service.count(HOME), 1);
    assert!(wanted(&section_request(&bench)).len() >= 3);
}

#[test]
fn today_puts_known_things_in_front() {
    let bench = Bench::signed_in();
    let items = json!([
        {"resourceType": "dailySongs", "subResourceType": "dailySong", "resourceId": "1",
         "title": "Daily", "subTitle": "", "reason": null, "coverUrl": "p",
         "firstSongPlayInfo": {"songData": {"id": 1, "artists": [], "name": "One"},
                               "songPrivilege": {"id": 1, "fee": 1, "pl": 1}}},
        {"resourceType": "dailySongs", "subResourceType": "style_dailySong", "title": "Style"},
        {"resourceType": "fm", "resourceId": "2", "title": "Roam", "subTitle": "more"},
        {"resourceType": "playList", "resourceId": "3", "title": "List", "reason": 5},
        {"resourceType": "playList", "resourceId": "[\"3\"]", "title": "Broken"},
        {"resourceType": "toplist", "resourceId": 4, "title": "Chart", "firstSongPlayInfo": 1},
        {"resourceType": "similarArtist", "resourceId": "[\"5\"]", "title": "Unknown"},
        {},
    ]);
    let answer = json!({"code": 200, "data": {"blockTitle": "Today", "items": items}});
    bench.service.say(TODAY, Say::json(answer));
    let section = block_on(bench.api.home_section(HomeKind::Today)).expect("an answer");
    let section = section.expect("a section");
    assert_eq!(&*section.title, "Today");
    let HomeContent::Features(features) = section.content else {
        panic!("not features");
    };
    let targets: Vec<FeatureTarget> = features.iter().map(|feature| feature.target).collect();
    assert_eq!(
        targets,
        [
            FeatureTarget::Daily,
            FeatureTarget::Roam,
            FeatureTarget::Playlist(PlaylistId(3)),
            FeatureTarget::Chart(PlaylistId(4)),
        ]
    );
    assert_eq!(ids(&features[0].songs), [1]);
    assert_eq!(features[0].songs[0].access.tag, Some(Tag::Vip));
    assert_eq!(features[0].subtitle, None);
    assert_eq!(features[1].subtitle.as_deref(), Some("more"));

    let seen = bench.service.seen();
    let time = seen.last().expect("a request").business()["clientTime"].clone();
    let shape: String = time
        .as_str()
        .expect("text")
        .chars()
        .map(|c| if c.is_ascii_digit() { '0' } else { c })
        .collect();
    assert_eq!(shape, "0000-00-00 00:00:00");

    let error = block_on(Bench::new().api.home_section(HomeKind::Today)).expect_err("nobody");
    assert_eq!(error.kind, ErrorKind::SignedOut);
}

#[test]
fn picked_episodes_are_not_taken_for_podcasts() {
    let bench = Bench::new();
    let path = "/api/pc/voicelist/rcmd/list";
    let answer = json!({"code": 200, "data": {"title": "For you", "recommendVoiceVOS": [
        {"id": 41, "name": "Talk", "picUrl": "t", "radioId": 4, "radioName": "Show", "djProgram": {
            "id": 41, "name": "Talk", "coverUrl": "t", "mainTrackId": 9, "duration": 5000,
            "listenerCount": 8, "serialNum": 1700000000123_u64, "songs": null,
            "radio": {"id": 4, "name": "Show", "picUrl": "s", "dj": null}}},
        {"id": 42, "name": "Lost", "radioId": 4, "djProgram": null},
    ]}});
    bench.service.say(path, Say::json(answer));
    let section = block_on(bench.api.home_section(HomeKind::EpisodePicks)).expect("an answer");
    let section = section.expect("a section");
    assert_eq!(&*section.title, "For you");
    let HomeContent::Episodes(episodes) = section.content else {
        panic!("not episodes");
    };
    let [episode] = &episodes[..] else {
        panic!("{} episodes", episodes.len());
    };
    assert_eq!((episode.id, &*episode.title), (EpisodeId(41), "Talk"));
    assert_eq!((episode.number, episode.play_count), (None, 8));
    let podcast = PodcastRef {
        id: PodcastId(4),
        title: "Show".into(),
        artwork: Artwork::Remote("s".into()),
    };
    assert_eq!(episode.podcast, podcast);
    let seen = bench.service.seen();
    assert_eq!(
        seen.last().expect("a request").business(),
        json!({"limit": "12"})
    );

    let none = json!({"code": 200, "data": {"recommendVoiceVOS": null}});
    bench.service.say(path, Say::json(none));
    assert_eq!(
        block_on(bench.api.home_section(HomeKind::EpisodePicks)),
        Ok(None)
    );
}

#[test]
fn daily_songs_come_with_their_reasons() {
    let bench = Bench::signed_in();
    let path = "/api/v3/discovery/recommend/songs";
    let answer = json!({"code": 200, "data": {
        "dailySongs": [
            {"id": 1, "name": "One", "ar": [{"id": 5, "name": "A"}], "reason": "often", "alg": "x",
             "privilege": {"id": 1, "fee": 1, "pl": 1}},
            {"id": 2, "name": "Two", "recommendReason": ""},
            {"id": 3, "name": "Three", "recommendReason": 5},
            {"name": "Lost"},
        ],
        "recommendReasons": [{"songId": 2, "reason": "new"}, {"songId": null}],
    }});
    bench.service.say(path, Say::json(answer));
    let songs = block_on(bench.api.daily_songs()).expect("songs");
    let reasons: Vec<_> = songs
        .iter()
        .map(|song| (song.song.id.0, song.reason.as_deref()))
        .collect();
    assert_eq!(reasons, [(1, Some("often")), (2, Some("new")), (3, None)]);
    assert_eq!(songs[0].song.access.tag, Some(Tag::Vip));
    assert_eq!((songs[0].alg.as_deref(), &songs[1].alg), (Some("x"), &None));
    let seen = bench.service.seen();
    assert_eq!(
        seen.last().expect("a request").business(),
        json!({"limit": "30"})
    );

    let error = block_on(Bench::new().api.daily_songs()).expect_err("nobody");
    assert_eq!(error.kind, ErrorKind::SignedOut);
}

#[test]
fn a_disliked_daily_song_can_be_replaced() {
    let bench = Bench::signed_in();
    let reasons = "/api/common/resource/dislike/reason";
    let answer = json!({"code": 200, "data": {"reasonOptions": [{"childOptions": [
        {"reason": "Not this one", "id": "1", "type": "dislike:song"},
    ]}]}});
    bench.service.say(reasons, Say::json(answer));
    let found = block_on(bench.api.dislike_reasons(SongId(1), MetIn::Daily)).expect("reasons");
    let [reason] = &found[..] else {
        panic!("{} reasons", found.len());
    };
    assert_eq!((reason.about, reason.undoable), (DislikeAbout::Song, true));
    let asked = bench.service.seen().last().expect("a request").business();
    assert_eq!(asked["targetScene"], "DAILY_SONG");

    let path = "/api/common/feed/resource/dislike";
    let dislike = |reason: &DislikeReason| {
        block_on(
            bench
                .api
                .dislike_daily(SongId(1), Some("x".into()), reason.clone()),
        )
        .map(|song| song.map(|song| (song.song.id.0, song.reason.as_deref().map(str::to_owned))))
    };
    let answer = json!({"code": 200, "data": {"repushResource":
        {"id": 2, "name": "Two", "ar": [], "reason": "instead"}}});
    bench.service.say(path, Say::json(answer));
    assert_eq!(dislike(reason), Ok(Some((2, Some("instead".to_owned())))));
    let sent = bench.service.seen().last().expect("a request").business();
    assert_eq!(sent["dislikeScene"], "DAILY_SONG");
    assert_eq!(
        (&sent["targetId"], &sent["alg"]),
        (&json!("1"), &json!("x"))
    );

    // It is disliked whatever comes back.
    for data in [
        json!(null),
        json!({"repushResource": null}),
        json!({"repushResource": "?"}),
    ] {
        let answer = json!({"code": 200, "data": data});
        bench.service.say(path, Say::json(answer));
        assert_eq!(dislike(reason), Ok(None));
    }
    bench.service.say(path, Say::json(json!({"code": 400})));
    assert_eq!(
        dislike(reason).expect_err("declined").kind,
        ErrorKind::Refused
    );
}

#[test]
fn charts_are_playlists_in_groups() {
    let bench = Bench::new();
    let path = "/api/toplist/detail/v2";
    let answer = json!({"code": 200, "data": [
        {"name": "Main", "list": [
            {"id": 1, "name": "Hot", "targetType": "PLAYLIST", "coverUrl": "p",
             "updateFrequency": "daily", "trackRankList": [
                {"trackId": 7, "rank": 1, "lastRank": 3, "songName": "s", "artistName": "a",
                 "coverImgUrl": "q"},
                {"trackId": 8, "rank": 2, "lastRank": 0, "songName": null},
                {"rank": 3},
            ]},
            {"id": 3, "name": "Untold", "targetType": "PLAYLIST", "trackRankList": [
                {"trackId": 7, "rank": 1, "lastRank": 0}, {"trackId": 8, "rank": 2}]},
            {"id": 0, "name": "Page", "targetType": "H5"},
        ]},
        {"name": "Pages", "list": [{"id": 0, "name": "Page", "targetType": "H5"}]},
        {"name": "More", "list": [
            {"id": 2, "name": "Plain", "targetType": "PLAYLIST", "coverUrl": null,
             "firstCoverUrl": "f", "trackRankList": null}]},
    ]});
    bench.service.say(path, Say::json(answer));
    let groups = block_on(bench.api.charts()).expect("charts");
    let names: Vec<&str> = groups.iter().map(|group| &*group.name).collect();
    assert_eq!(names, ["Main", "More"]);
    let [hot, untold] = &groups[0].charts[..] else {
        panic!("{} charts", groups[0].charts.len());
    };
    assert_eq!((hot.id, &*hot.schedule), (PlaylistId(1), "daily"));
    let ranks = |chart: &lapis_model::Chart| -> Vec<LastRank> {
        chart.top.iter().map(|entry| entry.last_rank).collect()
    };
    assert_eq!(ranks(hot), [LastRank::At(3), LastRank::New]);
    // Not even one place: this chart does not say who is new.
    assert_eq!(ranks(untold), [LastRank::Unknown; 2]);
    assert_eq!(hot.top[0].song, SongId(7));
    assert_eq!(groups[1].charts[0].artwork, Artwork::Remote("f".into()));

    bench
        .service
        .say(path, Say::json(json!({"code": 200, "data": "?"})));
    let error = block_on(bench.api.charts()).expect_err("no list");
    assert_eq!(error.kind, ErrorKind::Protocol);
}

#[test]
fn things_like_others_and_with_a_tag_are_lists() {
    let bench = Bench::signed_in();
    let last = || bench.service.seen().last().expect("a request").business();

    let answer = json!({"code": 200, "songs": [{"id": 2, "name": "Two", "duration": 5}]});
    bench
        .service
        .say("/api/v1/discovery/simiSong", Say::json(answer));
    let songs = block_on(bench.api.similar_songs(SongId(1))).expect("songs");
    assert_eq!(ids(&songs), [2]);
    assert_eq!(last(), json!({"songid": "1"}));

    let answer = json!({"code": 200, "artists": [{"id": 5, "name": "A", "albumSize": 3}, {}]});
    bench
        .service
        .say("/api/discovery/simiArtist", Say::json(answer));
    let artists = block_on(bench.api.similar_artists(ArtistId(4))).expect("artists");
    assert_eq!(artists.len(), 1);
    assert_eq!((artists[0].id, artists[0].album_count), (ArtistId(5), 3));
    assert_eq!(
        last(),
        json!({"artistid": "4", "limit": "20", "offset": "0", "total": "true"})
    );

    // What the account's own lists are is known only once they were asked for.
    let answer = json!({"code": 200, "playlists": [
        {"id": 12, "name": "Theirs", "userId": 8}, {"id": 11, "name": "Mine", "userId": 7},
        {"name": "Lost"},
    ]});
    let path = "/api/playlist/category/list";
    bench.service.say(path, Say::json(answer));
    let kinds = || -> Vec<PlaylistKind> {
        let lists = block_on(bench.api.tagged_playlists("folk".into())).expect("playlists");
        lists.iter().map(|list| list.kind).collect()
    };
    assert_eq!(kinds(), [PlaylistKind::Other, PlaylistKind::Own]);
    assert_eq!(
        last(),
        json!({"cat": "folk", "limit": "24", "newStyle": "true"})
    );
    block_on(lapis_model::Library::my_playlists(&bench.api)).expect("playlists");
    assert_eq!(kinds(), [PlaylistKind::Subscribed, PlaylistKind::Own]);
}
