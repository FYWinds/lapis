use std::sync::atomic::{AtomicI64, Ordering};

use futures_lite::future::block_on;
use lapis_model::{
    Access, AlbumId, AlbumRef, Artwork, Episode, EpisodeId, FileId, Origin, Playlist, PlaylistId,
    PlaylistKind, PlaylistSummary, PodcastId, PodcastRef, Song, SongId, Track, TrackEntry,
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
    get(me.see(state(1, Some(10), None)));
    get(me.save_layout(&Layout {
        pins: vec![Pin::Playlist(PlaylistId(1))],
        ..Layout::default()
    }));
    get(me.cache(CacheKey::new("page"), 7));
    for profile in [&nobody, &other] {
        assert!(words(profile).is_empty());
        assert!(get(profile.unfinished_episodes(9)).is_empty());
        assert!(get(profile.episodes(vec![EpisodeId(1)])).is_empty());
        assert!(get(profile.episodes_of(PodcastId(1))).is_empty());
        assert!(get(profile.lists(9)).is_empty());
        assert_eq!(get(profile.listening_time(vec![0, i64::MAX])), [secs(0)]);
        assert!(get(profile.most_played(0..i64::MAX, 9)).is_empty());
        assert_eq!(get(profile.queue()), None);
        assert_eq!(get(profile.layout()), Layout::default());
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
            file.execute_batch("INSERT INTO plays VALUES (1, 1700000000000, 5, 60000, 1)")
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
