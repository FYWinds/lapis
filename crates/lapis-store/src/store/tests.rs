use std::sync::atomic::{AtomicI64, Ordering};

use futures_lite::future::block_on;
use lapis_model::{
    Access, AlbumId, AlbumRef, ArtistRef, Artwork, Block, Episode, EpisodeId, FileId, Origin,
    Playability, Playlist, PlaylistId, PlaylistKind, PlaylistSummary, PodcastId, PodcastRef,
    Quality, Song, SongId, Tag, Track, TrackEntry,
};
use tempfile::TempDir;

use super::*;

const HOUR: i64 = 60 * 60 * 1000;
const ME: Option<UserId> = Some(UserId(1));

struct Setup {
    store: Store,
    time: Arc<AtomicI64>,
    dir: TempDir,
}

fn open(dir: &TempDir) -> Store {
    let database = Database::open(dir.path().join("lapis.db"), [SCHEMA]);
    Store::new(database, dir)
}

/// The clock advances by a millisecond every time it is read.
fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let time = Arc::new(AtomicI64::new(1_700_000_000_000));
    let clock = time.clone();
    Setup {
        store: open(&dir).with_clock(Arc::new(move || clock.fetch_add(1, Ordering::Relaxed))),
        time,
        dir,
    }
}

impl Setup {
    fn pass(&self, millis: i64) {
        self.time.fetch_add(millis, Ordering::Relaxed);
    }
}

fn get<T>(reply: Reply<T>) -> T {
    block_on(reply).unwrap()
}

fn secs(secs: u64) -> Duration {
    Duration::from_secs(secs)
}

fn words(profile: &Profile) -> Vec<Arc<str>> {
    let searches = get(profile.searches());
    searches.into_iter().map(|search| search.words).collect()
}

fn song(id: u64) -> Song {
    Song {
        id: SongId(id),
        title: format!("Song {id}").into(),
        subtitle: None,
        artists: [].into(),
        album: AlbumRef {
            id: Some(AlbumId(1)),
            name: "Album".into(),
            artwork: Artwork::None,
        },
        duration: secs(200),
        disc: 1,
        number: id as u32,
        released_at: None,
        in_cloud: false,
        loudness: None,
        access: Access::FREE,
    }
}

fn playlist(id: u64, songs: impl IntoIterator<Item = u64>) -> Playlist {
    let entries: Arc<[TrackEntry]> = songs
        .into_iter()
        .map(|song| TrackEntry {
            song: SongId(song),
            added_at: None,
            last_rank: Default::default(),
        })
        .collect();
    Playlist {
        summary: PlaylistSummary {
            id: PlaylistId(id),
            title: "Playlist".into(),
            artwork: Artwork::None,
            owner: None,
            kind: PlaylistKind::Own,
            private: false,
            song_count: Some(entries.len() as u32),
            songs_changed_at: None,
            play_count: 0,
        },
        description: None,
        tags: [].into(),
        created_at: 0,
        updated_at: 0,
        subscriber_count: 0,
        share_count: 0,
        comment_count: 0,
        songs: Vec::new(),
        entries,
    }
}

fn spot(index: u32) -> ListSpot {
    ListSpot {
        track: Track::Song(SongId(index.into())),
        index,
        count: 100,
        shuffled: false,
        position: secs(5),
    }
}

fn state(id: u64, songs: Option<u32>, changed_at: Option<i64>) -> CollectedState {
    CollectedState {
        item: Collected::Playlist(PlaylistId(id)),
        count: songs,
        changed_at,
    }
}

#[test]
fn accounts_do_not_see_each_other() {
    let setup = setup();
    let store = &setup.store;
    let [nobody, me, other] = [None, ME, Some(UserId(2))].map(|account| store.profile(account));
    get(me.add_search("words"));
    get(me.save_episode(EpisodeId(1), PodcastId(1), secs(60), secs(600)));
    get(me.save_list(Origin::Playlist(PlaylistId(1)), spot(3)));
    get(me.add_play(Track::Song(SongId(1)), secs(60), secs(200)));
    get(me.save_queue(vec![1, 2, 3], secs(9)));
    get(me.save_past_queue(summary(Origin::Daily, "", 0), vec![1], secs(9)));
    get(me.see(state(1, Some(10), None)));
    get(me.save_layout(&Layout {
        pins: vec![Pin::Playlist(PlaylistId(1))],
        ..Layout::default()
    }));
    get(me.note_addition(PlaylistId(1)));
    get(me.cache(CacheKey::new("page"), 7));
    for access in [PLAYABLE, WITHDRAWN, WITHDRAWN] {
        answer(&me, vec![rated(1, &access)], true);
        setup.pass(24 * HOUR);
    }
    assert_eq!(get(me.song_changes()).len(), 1);
    for profile in [&nobody, &other] {
        assert!(words(profile).is_empty());
        assert!(get(profile.unfinished_episodes(9)).is_empty());
        assert!(get(profile.episodes(vec![EpisodeId(1)])).is_empty());
        assert!(get(profile.episodes_of(PodcastId(1))).is_empty());
        assert!(get(profile.lists(9)).is_empty());
        assert_eq!(get(profile.listening_time(vec![0, i64::MAX])), [secs(0)]);
        assert!(get(profile.most_played(0..i64::MAX, 9)).is_empty());
        assert_eq!(get(profile.queue()), None);
        assert!(get(profile.song_changes()).is_empty());
        assert!(get(profile.past_queues()).is_empty());
        assert_eq!(get(profile.layout()), Layout::default());
        assert!(get(profile.additions()).is_empty());
        assert_eq!(get(profile.cached(CacheKey::<i32>::new("page"))), None);
        // This would be an update if what the other account saw counted here.
        assert!(get(profile.updates(vec![state(1, Some(99), None)])).is_empty());
    }
}

#[test]
fn the_latest_searches_are_kept() {
    let setup = setup();
    let profile = setup.store.profile(None);
    for number in 0..13 {
        drop(profile.add_search(&number.to_string()));
    }
    drop(profile.add_search("5"));
    let before = get(profile.searches());
    assert_eq!(before.len(), 12);
    let ends = [&before[0], &before[1], &before[11]].map(|search| &*search.words);
    assert_eq!(ends, ["5", "12", "1"]);
    // Clearing can be undone.
    get(profile.clear_searches());
    assert!(words(&profile).is_empty());
    get(profile.restore_searches(before.clone()));
    assert_eq!(get(profile.searches()), before);
}

#[test]
fn the_playlist_added_to_last_comes_first() {
    let setup = setup();
    let profile = setup.store.profile(ME);
    for id in [1, 2, 3, 1] {
        get(profile.note_addition(PlaylistId(id)));
    }
    assert_eq!(get(profile.additions()), [1, 3, 2].map(PlaylistId));
}

#[test]
fn an_episode_goes_on_where_it_was_left() {
    let setup = setup();
    let profile = setup.store.profile(ME);
    let save = |episode, at| {
        get(profile.save_episode(EpisodeId(episode), PodcastId(7), secs(at), secs(600)));
    };
    let one = |episode| get(profile.episodes(vec![EpisodeId(episode)])).pop();
    save(1, 300);
    save(2, 30);
    // Briefly playing the start again does not change the position.
    save(1, 3);
    assert_eq!(one(1).unwrap().resume_at(), secs(300));

    let unfinished = || -> Vec<u64> {
        let episodes = get(profile.unfinished_episodes(9));
        episodes.iter().map(|one| one.progress.episode.0).collect()
    };
    assert_eq!(unfinished(), [2, 1]);
    save(1, 586);
    assert!(one(1).unwrap().resume_at().is_zero());
    assert_eq!(unfinished(), [2]);

    let before = one(2).unwrap();
    get(profile.forget_episode(EpisodeId(2)));
    assert!(unfinished().is_empty());
    get(profile.restore_episode(before));
    assert_eq!(one(2), Some(before));
}

#[test]
fn the_latest_lists_can_be_gone_on_with() {
    let setup = setup();
    let profile = setup.store.profile(ME);
    let album = |id| Origin::Album(AlbumId(id));
    for id in 0..52 {
        drop(profile.save_list(album(id), spot(1)));
    }
    drop(profile.save_list(album(2), spot(3)));
    let lists = get(profile.lists(u32::MAX));
    assert_eq!(lists.len(), 50);
    assert_eq!((lists[0].origin, lists[0].spot), (album(2), spot(3)));
    assert_eq!((lists[1].origin, lists[49].origin), (album(51), album(3)));

    // An entry from another version. The others are still returned.
    get(profile.run(|file, _| {
        file.execute(
            r#"UPDATE lists SET origin = '{"hologram":2}' WHERE number = 3"#,
            [],
        )
    }));
    assert_eq!(get(profile.lists(1))[0].origin, album(51));
}

#[test]
fn a_list_from_an_earlier_version_was_not_shuffled() {
    let dir = tempfile::tempdir().unwrap();
    let old = Schema {
        steps: &SCHEMA.steps[..1],
        ..SCHEMA
    };
    let database = Database::open(dir.path().join("lapis.db"), [old]);
    get(database.run(|file| {
        file.execute_batch(
            r#"INSERT INTO lists VALUES (1, '{"album":7}', '{"song":3}', 3, 100, 5000, 1)"#,
        )
    }));
    drop(database);
    let profile = open(&dir).profile(ME);
    let spots = || -> Vec<_> {
        let lists = get(profile.lists(9));
        lists.iter().map(|list| list.spot).collect()
    };
    assert_eq!(spots(), [spot(3)]);
    let shuffled = ListSpot {
        shuffled: true,
        ..spot(4)
    };
    get(profile.save_list(Origin::Album(AlbumId(7)), shuffled));
    assert_eq!(spots(), [shuffled]);
}

fn summary(origin: Origin, name: &str, index: u32) -> QueueSummary {
    QueueSummary {
        origin,
        name: name.into(),
        track: Track::Song(SongId(1)),
        index,
        count: 9,
        is_heartbeat: false,
    }
}

#[test]
fn a_list_does_not_push_out_the_queues_of_others() {
    let setup = setup();
    let profile = setup.store.profile(ME);
    let save = |origin, name: &str, index: u32| {
        let about = summary(origin, name, index);
        get(profile.save_past_queue(about, vec![index as u8], secs(index.into())));
    };
    let kept = || -> Vec<u32> {
        let queues = get(profile.past_queues());
        queues.iter().map(|queue| queue.about.index).collect()
    };
    save(Origin::Search, "rain", 1);
    save(Origin::Search, "snow", 2);
    save(Origin::Daily, "", 3);
    for index in 4..9 {
        // Playlists can be renamed.
        let name = index.to_string();
        save(Origin::Playlist(PlaylistId(1)), &name, index);
    }
    save(Origin::Search, "rain", 9);
    assert_eq!(kept(), [9, 8, 3, 2]);
    save(Origin::Album(AlbumId(1)), "", 10);
    save(Origin::Album(AlbumId(2)), "", 11);
    assert_eq!(kept(), [11, 10, 9, 8, 3]);

    let id = get(profile.past_queues())[2].id;
    let saved = get(profile.past_queue(id)).unwrap();
    assert_eq!((saved.data, saved.position), (vec![9], secs(9)));
    get(profile.forget_past_queue(Origin::Search, "snow".into()));
    assert_eq!(kept(), [11, 10, 9, 8, 3]);
    get(profile.forget_past_queue(Origin::Search, "rain".into()));
    assert_eq!(kept(), [11, 10, 8, 3]);
    assert_eq!(get(profile.past_queue(id)), None);
}

#[test]
fn plays_from_earlier_versions_are_kept() {
    for steps in 1..SCHEMA.steps.len() {
        let dir = tempfile::tempdir().unwrap();
        let old = Schema {
            steps: &SCHEMA.steps[..steps],
            ..SCHEMA
        };
        let database = Database::open(dir.path().join("lapis.db"), [old]);
        get(database.run(|file| {
            file.execute_batch(
                "INSERT INTO plays (owner, at, song, listened, counts)
                 VALUES (1, 1700000000000, 5, 60000, 1)",
            )
        }));
        drop(database);
        let profile = open(&dir).profile(ME);
        let file = Track::File(FileId(5));
        get(profile.add_play(file, secs(60), secs(200)));
        let always = Duration::from_millis(profile.now() as u64);
        let mut played = get(profile.last_played(always));
        played.sort_by_key(|(_, at)| *at);
        let tracks: Vec<_> = played.iter().map(|(track, _)| *track).collect();
        assert_eq!(tracks, [Track::Song(SongId(5)), file], "from step {steps}");
    }
}

#[test]
fn listening_adds_up() {
    let setup = setup();
    let profile = setup.store.profile(ME);
    let start = setup.time.load(Ordering::Relaxed);
    let play = |track, listened, duration| {
        get(profile.add_play(track, secs(listened), secs(duration)));
    };
    let [first, second, short] = [1, 2, 3].map(|id| Track::Song(SongId(id)));
    play(first, 200, 200);
    // Skipped: only the time counts.
    play(second, 5, 200);
    setup.pass(24 * HOUR);
    play(second, 30, 200);
    play(second, 40, 200);
    play(short, 10, 20);
    play(Track::Episode(EpisodeId(1)), 900, 3000);
    play(Track::File(FileId(1)), 60, 200);

    let day = |number: i64| start + number * 24 * HOUR;
    let days = get(profile.listening_time(vec![day(0), day(1), day(2), day(3)]));
    assert_eq!(days, [secs(205), secs(1040), secs(0)]);
    let plays = |song, times, listened| SongPlays {
        song: SongId(song),
        times,
        listened: secs(listened),
    };
    assert_eq!(
        get(profile.most_played(day(0)..day(3), 2)),
        [plays(2, 2, 75), plays(1, 1, 200)]
    );
    assert_eq!(
        get(profile.most_played(day(1)..day(2), 9)),
        [plays(2, 2, 70), plays(3, 1, 10)]
    );
}

#[test]
fn the_last_play_of_each_song_and_file_is_known() {
    let setup = setup();
    let profile = setup.store.profile(ME);
    let start = setup.time.load(Ordering::Relaxed);
    let play = |track| get(profile.add_play(track, secs(5), secs(200)));
    let song = |id| Track::Song(SongId(id));
    play(song(1));
    setup.pass(24 * HOUR);
    for track in [
        song(2),
        Track::File(FileId(2)),
        Track::Episode(EpisodeId(3)),
        song(2),
    ] {
        play(track);
        setup.pass(HOUR);
    }
    let mut played = get(profile.last_played(secs(20 * 60 * 60)));
    played.sort_by_key(|(_, at)| *at);
    let hours = played.iter().map(|(_, at)| (at - start) / HOUR);
    assert_eq!(hours.collect::<Vec<_>>(), [25, 27]);
    let tracks = played.iter().map(|(track, _)| *track);
    assert_eq!(
        tracks.collect::<Vec<_>>(),
        [Track::File(FileId(2)), song(2)]
    );
}

#[test]
fn a_collection_has_updates_until_they_are_seen() {
    let setup = setup();
    let profile = setup.store.profile(ME);
    let updates = |playlists: &[CollectedState]| {
        let updates = get(profile.updates(playlists.to_vec()));
        let pairs = updates
            .iter()
            .map(|update| (update.item.key().1, update.added));
        pairs.collect::<Vec<_>>()
    };
    let first = [
        state(1, Some(10), Some(1)),
        state(2, Some(10), Some(1)),
        state(3, Some(5), None),
    ];
    assert_eq!(updates(&first), []);
    let second = [
        state(1, Some(16), Some(2)),
        state(2, Some(9), Some(2)),
        state(3, Some(5), None),
    ];
    for _ in 0..2 {
        assert_eq!(updates(&second), [(1, 6), (2, 0)]);
    }
    get(profile.see(second[0]));
    assert_eq!(updates(&second), [(2, 0)]);

    // If a number is missing, it is unknown whether the playlist grew.
    for (count, expected) in [
        (None, vec![]),
        (Some(30), vec![]),
        (None, vec![]),
        (Some(32), vec![(4, 2)]),
    ] {
        assert_eq!(updates(&[state(4, count, None)]), expected);
    }
}

#[test]
fn a_layout_survives_parts_nobody_knows() {
    let setup = setup();
    let profile = setup.store.profile(ME);
    get(profile.save_layout(&Layout::default()));
    let odd = r#"{
        "pins": ["home", "hologram", {"playlist": 4}],
        "shelves": [{"shelf": "podcasts", "shown": false}, {"shelf": "smells", "shown": true}],
        "tiles": ["week", {"chart": 2}, "hologram"],
        "wallpaper": 1
    }"#;
    get(profile.run(move |file, owner| {
        file.execute(
            "UPDATE layouts SET data = ? WHERE owner = ?",
            rusqlite::params![odd, owner],
        )
    }));
    let layout = get(profile.layout());
    assert_eq!(layout.pins, [Pin::Home, Pin::Playlist(PlaylistId(4))]);
    assert_eq!(layout.shelves.len(), HomeShelf::ALL.len());
    assert!(layout.shelves[0].shelf == HomeShelf::Podcasts && !layout.shelves[0].shown);
    let usual = Layout::default().tiles;
    let expected = [
        HomeTile::Week,
        HomeTile::Chart(PlaylistId(2)),
        usual[2],
        usual[3],
    ];
    assert_eq!(layout.tiles[..4], expected);
}

#[test]
fn a_playlist_is_there_before_the_service_answers() {
    let setup = setup();
    let profile = setup.store.profile(ME);
    let mut fresh = playlist(1, [3, 1, 2]);
    fresh.songs = vec![song(3)];
    get(profile.cache_playlist(fresh.clone()));
    get(profile.cache_songs(vec![song(2)]));
    let cached = get(profile.cached_playlist(PlaylistId(1))).unwrap();
    fresh.songs = vec![song(3), song(2)];
    assert_eq!(cached.value, fresh);
    let entries = get(profile.cached_entries(PlaylistId(1))).unwrap();
    assert_eq!(
        (&*entries.entries, entries.songs.len()),
        (&*fresh.entries, 0)
    );

    get(profile.cache(CacheKey::new("page"), "text"));
    // From a version that stored another type under this key.
    assert_eq!(get(profile.cached(CacheKey::<Vec<u8>>::new("page"))), None);
}

#[test]
fn what_was_not_used_for_longest_leaves_the_cache() {
    let setup = setup();
    let store = Store {
        cache_limit: 10_000,
        ..setup.store.clone()
    };
    let [me, other] = [ME, None].map(|account| store.profile(account));
    let page = |profile: &Profile, key: &str| {
        setup.pass(2 * HOUR);
        get(profile.cache(CacheKey::new(key), "x".repeat(2000)));
    };
    page(&other, "1");
    for key in ["2", "3", "4"] {
        page(&me, key);
    }
    setup.pass(2 * HOUR);
    let has =
        |profile: &Profile, key: &str| get(profile.cached(CacheKey::<String>::new(key))).is_some();
    assert!(has(&other, "1"));
    page(&me, "5");
    // This exceeds the limit, so the cache shrinks to nine tenths of it.
    page(&me, "6");
    assert!(!has(&me, "2") && !has(&me, "3"));
    assert!(has(&other, "1") && has(&me, "4") && has(&me, "5") && has(&me, "6"));
}

#[test]
fn clearing_the_cache_makes_its_file_smaller() {
    let setup = setup();
    let profile = setup.store.profile(ME);
    let size = || {
        get(setup.store.cache.flush());
        let file = setup.dir.path().join("cache.db");
        std::fs::metadata(file).unwrap().len()
    };
    get(profile.cache(CacheKey::new("page"), "x".repeat(500_000)));
    assert!(size() > 500_000);
    get(setup.store.clear_cache());
    assert!(size() < 100_000);
}

#[test]
fn everything_is_there_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir);
    let profile = store.profile(ME);
    // Nothing waits for the replies.
    drop(profile.save_queue(vec![5; 100_000], secs(3)));
    drop(profile.save_position(secs(42)));
    drop(profile.add_search("words"));
    drop((store, profile));
    let store = open(&dir);
    let profile = store.profile(ME);
    let queue = |data: &[u8], position| {
        let (data, position) = (data.into(), secs(position));
        Some(SavedQueue { data, position })
    };
    assert_eq!(get(profile.queue()), queue(&[5; 100_000], 42));
    assert_eq!(words(&profile).len(), 1);
    // The position belonged to the previous queue.
    drop(profile.save_queue(vec![1], secs(8)));
    assert_eq!(get(profile.queue()), queue(&[1], 8));
}

#[test]
fn reading_goes_on_when_the_cache_cannot_be_written_or_is_damaged() {
    let setup = setup();
    let profile = setup.store.profile(ME);
    let episode = Episode {
        id: EpisodeId(1),
        title: "Episode".into(),
        artwork: Artwork::None,
        podcast: PodcastRef {
            id: PodcastId(7),
            title: "Podcast".into(),
            artwork: Artwork::None,
        },
        host: None,
        play_count: 1,
        mark: None,
        number: None,
        published_at: None,
        duration: secs(600),
        description: None,
        songs: Vec::new(),
    };
    get(profile.cache_episodes(vec![episode.clone()]));
    get(profile.save_episode(EpisodeId(1), PodcastId(7), secs(60), secs(600)));
    let unfinished = || -> Vec<_> {
        let episodes = get(profile.unfinished_episodes(9));
        episodes.into_iter().map(|one| one.episode).collect()
    };
    let change = |sql| get(setup.store.cache.run(move |file| file.execute_batch(sql)));
    setup.pass(2 * HOUR);
    change("PRAGMA query_only = ON");
    assert_eq!(unfinished(), [Some(episode)]);
    change("PRAGMA query_only = OFF; DROP TABLE cache");
    assert_eq!(unfinished(), [None]);
}

const PLAYABLE: Access = Access {
    best: Some(Quality::Lossless),
    ..Access::FREE
};
const WITHDRAWN: Access = blocked(Block::NoCopyright);
const EXCERPT: Access = Access {
    tag: Some(Tag::Trial),
    ..PLAYABLE
};
const MEMBER: Asker = Asker {
    is_member: true,
    mainland: true,
};

const fn blocked(why: Block) -> Access {
    Access {
        play: Playability::Blocked(why),
        greyed: matches!(why, Block::NoCopyright | Block::Region | Block::Unreleased),
        ..PLAYABLE
    }
}

/// Every two songs have the same artist.
fn rated(id: u64, access: &Access) -> Arc<Song> {
    let artist = ArtistRef {
        id: None,
        name: format!("Artist {}", id / 2).into(),
    };
    Arc::new(Song {
        artists: [artist].into(),
        access: access.clone(),
        ..song(id)
    })
}

/// Passes an answer with these songs to the profile.
fn answer(profile: &Profile, songs: Vec<Arc<Song>>, mainland: bool) {
    let ids: Vec<SongId> = songs.iter().map(|song| song.id).collect();
    get(profile.watch_songs(ids.clone()));
    let by = Asker {
        is_member: true,
        mainland,
    };
    get(profile.check_songs(ids, songs, by));
}

fn changes(profile: &Profile) -> Vec<(u64, Availability)> {
    let changes = get(profile.song_changes());
    let changes = changes.iter().map(|change| (change.song.0, change.now));
    changes.collect()
}

#[test]
fn a_song_that_stays_unavailable_is_reported_until_seen() {
    let setup = setup();
    let profile = setup.store.profile(ME);
    let lost = Availability::Blocked(Block::NoCopyright);
    let see = |access| answer(&profile, vec![rated(1, &access)], true);
    // The first state is not a change, whatever it is.
    answer(&profile, vec![rated(2, &WITHDRAWN)], true);
    see(PLAYABLE);
    assert!(get(profile.unchecked_songs()).is_empty());

    setup.pass(24 * HOUR);
    let found = setup.time.load(Ordering::Relaxed);
    see(WITHDRAWN);
    setup.pass(HOUR);
    see(WITHDRAWN);
    // It may have been a mistake of the service.
    assert_eq!(changes(&profile), []);
    setup.pass(12 * HOUR);
    assert_eq!(get(profile.unchecked_songs()), [SongId(1)]);
    see(WITHDRAWN);
    let reported = get(profile.song_changes());
    assert_eq!((&*reported[0].title, reported[0].now), ("Song 1", lost));
    assert!((found..found + HOUR).contains(&reported[0].found_at));

    get(profile.dismiss_song_changes(vec![SongId(1)]));
    setup.pass(24 * HOUR);
    see(WITHDRAWN);
    assert_eq!(changes(&profile), []);
    for _ in 0..2 {
        see(PLAYABLE);
        setup.pass(12 * HOUR);
    }
    assert_eq!(changes(&profile), [(1, Availability::Playable)]);

    // Something in the answer may have been unreadable.
    for _ in 0..2 {
        let asked = vec![SongId(1), SongId(2)];
        get(profile.check_songs(asked, vec![rated(2, &WITHDRAWN)], MEMBER));
        setup.pass(12 * HOUR);
    }
    assert_eq!(changes(&profile), [(1, Availability::Playable)]);
    // The song is no longer in the catalog.
    for _ in 0..2 {
        get(profile.check_songs(vec![SongId(1)], Vec::new(), MEMBER));
        setup.pass(12 * HOUR);
    }
    let reported = get(profile.song_changes());
    assert_eq!(&*reported[0].title, "Song 1");
    assert_eq!(reported[0].now, Availability::Missing);

    get(profile.watch_only(vec![SongId(2)]));
    assert_eq!(changes(&profile), []);
}

#[test]
fn changes_of_the_account_or_the_address_are_not_reported() {
    let member_song = Access {
        tag: Some(Tag::Vip),
        ..PLAYABLE
    };
    let for_members = Access {
        tag: Some(Tag::Vip),
        ..blocked(Block::Payment)
    };
    let to_buy = Access {
        tag: Some(Tag::Paid),
        ..blocked(Block::Payment)
    };
    let bought = Access {
        tag: Some(Tag::Paid),
        ..PLAYABLE
    };
    // The state before and after, each with the setting for the address.
    let cases = [
        ("expired", (member_song, true), (for_members, true)),
        ("bought", (to_buy.clone(), true), (bought, true)),
        (
            "released",
            (blocked(Block::Unreleased), true),
            (PLAYABLE, true),
        ),
        ("abroad", (PLAYABLE, false), (blocked(Block::Region), false)),
        ("turned off", (PLAYABLE, true), (WITHDRAWN, false)),
        ("turned on", (WITHDRAWN, false), (PLAYABLE, true)),
        ("no rights", (WITHDRAWN, true), (Access::FREE, true)),
        ("only an excerpt", (WITHDRAWN, true), (EXCERPT, true)),
    ];
    for (what, before, after) in cases {
        let setup = setup();
        let profile = setup.store.profile(ME);
        for (access, mainland) in [&before, &after, &after] {
            answer(&profile, vec![rated(1, access)], *mainland);
            setup.pass(8 * 24 * HOUR);
        }
        assert_eq!(changes(&profile), [], "{what}");
    }
    let sold = Availability::Blocked(Block::Payment);
    for after in [&to_buy, &EXCERPT] {
        let setup = setup();
        let profile = setup.store.profile(ME);
        for access in [&PLAYABLE, after, after] {
            answer(&profile, vec![rated(1, access)], true);
            setup.pass(24 * HOUR);
        }
        assert_eq!(changes(&profile), [(1, sold)]);
    }
    // Without a membership, most excerpts are of songs that need one.
    let setup = setup();
    let profile = setup.store.profile(ME);
    answer(&profile, vec![rated(1, &PLAYABLE)], true);
    for _ in 0..2 {
        let nobody = Asker {
            is_member: false,
            ..MEMBER
        };
        get(profile.check_songs(vec![SongId(1)], vec![rated(1, &EXCERPT)], nobody));
        setup.pass(24 * HOUR);
    }
    assert_eq!(changes(&profile), []);
}

#[test]
fn deleting_a_file_from_the_cloud_drive_is_not_a_change() {
    let setup = setup();
    let profile = setup.store.profile(ME);
    let uploaded = Arc::new(Song {
        in_cloud: true,
        ..Song::clone(&rated(1, &PLAYABLE))
    });
    let withdrawn = rated(1, &WITHDRAWN);
    let answers = [&withdrawn, &uploaded, &uploaded, &withdrawn, &withdrawn];
    for song in answers {
        answer(&profile, vec![song.clone()], true);
        setup.pass(24 * HOUR);
        assert_eq!(changes(&profile), []);
    }
}

#[test]
fn songs_of_many_artists_do_not_disappear_at_once() {
    let setup = setup();
    let profile = setup.store.profile(ME);
    let all = |access: &dyn Fn(u64) -> Access| {
        let songs = (0..100).map(|id| rated(id, &access(id))).collect();
        answer(&profile, songs, false);
        setup.pass(5 * 24 * HOUR);
    };
    all(&|_| PLAYABLE);
    // Abroad for two weeks. One of the songs is withdrawn in the meantime.
    for _ in 0..3 {
        all(&|id| if id < 40 { WITHDRAWN } else { PLAYABLE });
    }
    assert_eq!(changes(&profile), []);
    // Back home, only some of the songs are asked for at first.
    let some = (3..38).map(|id| rated(id, &PLAYABLE)).collect();
    answer(&profile, some, false);
    assert_eq!(changes(&profile), []);
    all(&|id| if id == 1 { WITHDRAWN } else { PLAYABLE });
    let lost = Availability::Blocked(Block::NoCopyright);
    assert_eq!(changes(&profile), [(1, lost)]);
}

#[test]
fn a_label_can_withdraw_everything_of_an_artist() {
    let setup = setup();
    let profile = setup.store.profile(ME);
    let by_one = |id: u64, access: &Access| {
        let artists = rated(0, access).artists.clone();
        let song = Song::clone(&rated(id, access));
        Arc::new(Song { artists, ..song })
    };
    for access in [&PLAYABLE, &WITHDRAWN, &WITHDRAWN] {
        let songs = (0..30).map(|id| by_one(id, access));
        let others = (30..60).map(|id| rated(id, &PLAYABLE));
        answer(&profile, songs.chain(others).collect(), true);
        setup.pass(24 * HOUR);
    }
    assert_eq!(changes(&profile).len(), 30);
}
