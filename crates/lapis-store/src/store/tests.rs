use std::sync::atomic::{AtomicI64, Ordering};

use futures_lite::future::block_on;
use lapis_model::{
    Access, AlbumId, AlbumRef, Artwork, Episode, EpisodeId, FileId, HomeContent, HomeKind,
    HomeSection, Origin, Playlist, PlaylistId, PlaylistKind, PlaylistSummary, PodcastId,
    PodcastRef, Song, SongId, Track, TrackEntry,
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

/// Every look at the clock takes a millisecond.
fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let time = Arc::new(AtomicI64::new(1_700_000_000_000));
    let clock = time.clone();
    Setup {
        store: Store::open(dir.path())
            .with_clock(Arc::new(move || clock.fetch_add(1, Ordering::Relaxed))),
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

/// Something of every kind.
fn fill(profile: &Profile) {
    get(profile.add_search("words"));
    get(profile.save_episode(EpisodeId(1), PodcastId(1), secs(60), secs(600)));
    get(profile.save_list(Origin::Playlist(PlaylistId(1)), spot(3)));
    get(profile.add_play(Track::Song(SongId(1)), secs(60), secs(200)));
    get(profile.save_queue(vec![1, 2, 3], secs(9)));
    get(profile.see(state(1, 10, None)));
    get(profile.save_layout(&Layout {
        pins: vec![Pin::Playlist(PlaylistId(1))],
        ..Layout::default()
    }));
    get(profile.cache(CacheKey::other("page"), 7));
}

/// How many rows each owner has in each table that has owners.
fn rows(store: &Store, owner: i64) -> Vec<(String, i64)> {
    let mut rows = rows_in(store.database(), owner);
    rows.extend(rows_in(&store.cache, owner));
    rows
}

fn rows_in(database: &Database, owner: i64) -> Vec<(String, i64)> {
    get(database.run(move |file| {
        let mut tables = file.prepare(
            "SELECT m.name FROM sqlite_schema m JOIN pragma_table_info(m.name) c
             WHERE m.type = 'table' AND c.name = 'owner'",
        )?;
        let tables: Vec<String> = tables
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        tables
            .into_iter()
            .map(|table| {
                let count = format!("SELECT count(*) FROM {table} WHERE owner = ?");
                let count = file.query_row(&count, [owner], |row| row.get(0))?;
                Ok((table, count))
            })
            .collect()
    }))
}

#[test]
fn accounts_do_not_see_each_other_and_can_be_erased() {
    let setup = setup();
    let store = &setup.store;
    let [nobody, me, other] = [None, ME, Some(UserId(2))].map(|account| store.profile(account));
    fill(&me);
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
        assert_eq!(get(profile.cached(CacheKey::<i32>::other("page"))), None);
        // Would be an update if what the other one saw counted.
        assert!(get(profile.updates(vec![state(1, 99, None)])).is_empty());
    }

    fill(&nobody);
    fill(&other);
    let before = rows(store, 1);
    assert!(before.iter().all(|(_, count)| *count == 1), "{before:?}");
    get(other.erase());
    assert!(rows(store, 2).iter().all(|(_, count)| *count == 0));
    assert_eq!(rows(store, 1), before);
    assert_eq!(rows(store, 0), before);
}

#[test]
fn the_latest_searches_are_kept() {
    let setup = setup();
    let profile = setup.store.profile(None);
    for number in 0..20 {
        drop(profile.add_search(&format!(" {number} ")));
    }
    drop(profile.add_search("  "));
    drop(profile.add_search("10"));
    let kept = words(&profile);
    assert_eq!(kept.len(), 12);
    assert_eq!([&*kept[0], &*kept[1], &*kept[11]], ["10", "19", "8"]);

    // Removing and clearing can be undone.
    let before = get(profile.searches());
    get(profile.remove_search("19"));
    assert_eq!(&*words(&profile)[1], "18");
    get(profile.restore_searches([before[1].clone()]));
    assert_eq!(get(profile.searches()), before);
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
    save(1, 4);
    assert_eq!(one(1), None);
    save(1, 300);
    save(2, 30);
    assert_eq!(one(1).unwrap().resume_at(), secs(300));
    // Looking into it from the start again is not listening.
    save(1, 3);
    assert_eq!(one(1).unwrap().resume_at(), secs(300));

    let unfinished = || -> Vec<u64> {
        let episodes = get(profile.unfinished_episodes(9));
        episodes.iter().map(|one| one.progress.episode.0).collect()
    };
    assert_eq!(unfinished(), [2, 1]);
    save(1, 586);
    let finished = one(1).unwrap();
    assert!(finished.finished && finished.resume_at().is_zero());
    assert_eq!(unfinished(), [2]);

    let before = one(2).unwrap();
    get(profile.finish_episode(EpisodeId(2)));
    assert!(unfinished().is_empty());
    assert_eq!(get(profile.episodes_of(PodcastId(7))).len(), 2);
    get(profile.restore_episode(before));
    assert_eq!(one(2), Some(before));
}

fn spot(index: u32) -> ListSpot {
    ListSpot {
        track: Track::Song(SongId(index.into())),
        index,
        count: 100,
        position: secs(5),
    }
}

#[test]
fn lists_can_be_gone_on_with() {
    let setup = setup();
    let profile = setup.store.profile(ME);
    let album = Origin::Album(AlbumId(1));
    let list = Origin::Playlist(PlaylistId(1));
    get(profile.save_list(album, spot(1)));
    get(profile.save_list(list, spot(2)));
    get(profile.save_list(album, spot(3)));
    let lists = get(profile.lists(9));
    let left: Vec<_> = lists.iter().map(|list| (list.origin, list.spot)).collect();
    assert_eq!(left, [(album, spot(3)), (list, spot(2))]);
    get(profile.forget_list(album));
    for id in 10..70 {
        drop(profile.save_list(Origin::Album(AlbumId(id)), spot(0)));
    }
    let lists = get(profile.lists(u32::MAX));
    assert_eq!(lists.len(), 50);
    assert_eq!(lists[0].origin, Origin::Album(AlbumId(69)));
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
    play(second, 5, 200);
    setup.pass(24 * HOUR);
    play(second, 30, 200);
    play(second, 40, 200);
    play(short, 10, 20);
    play(Track::Episode(EpisodeId(1)), 900, 3000);
    play(Track::File(FileId(1)), 60, 200);
    play(Track::Song(SongId(0)), 40, 200);

    let day = |number: i64| start + number * 24 * HOUR;
    let days = get(profile.listening_time(vec![day(0), day(1), day(2), day(3)]));
    assert_eq!(days, [secs(205), secs(1080), secs(0)]);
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
fn the_queue_comes_back_with_its_position() {
    let setup = setup();
    let profile = setup.store.profile(ME);
    drop(profile.save_queue(vec![0, 255, 7], secs(1)));
    drop(profile.save_position(secs(42)));
    let saved = |data: &[u8], position| SavedQueue {
        data: data.into(),
        position: secs(position),
    };
    assert_eq!(get(profile.queue()), Some(saved(&[0, 255, 7], 42)));
    drop(profile.save_queue(vec![1], secs(0)));
    assert_eq!(get(profile.queue()), Some(saved(&[1], 0)));
}

fn state(id: u64, songs: u32, changed_at: Option<i64>) -> CollectedState {
    CollectedState {
        item: Collected::Playlist(PlaylistId(id)),
        count: Some(songs),
        changed_at,
    }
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
        state(1, 10, Some(1)),
        state(2, 10, Some(1)),
        state(3, 5, None),
    ];
    assert_eq!(updates(&first), []);
    let second = [
        state(1, 16, Some(2)),
        state(2, 9, Some(2)),
        state(3, 5, None),
    ];
    for _ in 0..2 {
        assert_eq!(updates(&second), [(1, 6), (2, 0)]);
    }
    get(profile.see(second[0]));
    assert_eq!(updates(&second), [(2, 0)]);

    // Something else with the same number.
    let podcast = |count, changed_at| CollectedState {
        item: Collected::Podcast(PodcastId(1)),
        count: Some(count),
        changed_at: Some(changed_at),
    };
    assert_eq!(updates(&[podcast(3, 50)]), []);
    let update = get(profile.updates(vec![podcast(4, 60)]));
    assert_eq!((update[0].added, update[0].since), (1, Some(50)));

    // Nobody knows whether it grew when a number is missing.
    let vague = |count| CollectedState {
        item: Collected::Playlist(PlaylistId(4)),
        count,
        changed_at: None,
    };
    for (count, expected) in [
        (None, None),
        (Some(30), None),
        (None, None),
        (Some(30), None),
        (Some(32), Some(2)),
    ] {
        let update = get(profile.updates(vec![vague(count)]));
        assert_eq!(update.first().map(|update| update.added), expected);
    }
}

#[test]
fn a_layout_survives_parts_nobody_knows() {
    let setup = setup();
    let profile = setup.store.profile(ME);
    let mut layout = Layout {
        pins: vec![Pin::Home, Pin::Artist(lapis_model::ArtistId(5))],
        playlists: vec![PlaylistId(3), PlaylistId(1)],
        folded: vec![SidebarSection::Own],
        ..Layout::default()
    };
    layout.shelves.reverse();
    layout.shelves[0].shown = false;
    layout.tiles[2] = HomeTile::Playlist(PlaylistId(9));
    get(profile.save_layout(&layout));
    assert_eq!(get(profile.layout()), layout);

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
    assert_eq!(layout.shelves.len(), 8);
    assert!(layout.shelves[0].shelf == HomeShelf::Podcasts && !layout.shelves[0].shown);
    let expected = [
        HomeTile::Week,
        HomeTile::Chart(PlaylistId(2)),
        HomeTile::Resume,
        HomeTile::NewReleases,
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
    get(profile.cache_songs(vec![song(2), song(8)]));
    let cached = get(profile.cached_playlist(PlaylistId(1))).unwrap();
    fresh.songs = vec![song(3), song(2)];
    assert_eq!(cached.value, fresh);
    assert_eq!(get(profile.cached_playlist(PlaylistId(2))), None);
    let ids = [8, 5, 3].map(SongId).to_vec();
    assert_eq!(get(profile.cached_songs(ids)), [song(8), song(3)]);

    get(profile.cache(CacheKey::other("page"), "text"));
    let page = get(profile.cached(CacheKey::<String>::other("page"))).unwrap();
    assert_eq!(page.value, "text");
    assert!(page.saved_at > cached.saved_at);
    // From a version that kept something else there.
    assert_eq!(
        get(profile.cached(CacheKey::<Vec<u8>>::other("page"))),
        None
    );
}

#[test]
fn what_was_not_used_for_longest_leaves_the_cache() {
    let setup = setup();
    let store = setup.store.clone().with_cache_limit(10_000);
    let [me, other] = [ME, None].map(|account| store.profile(account));
    let page = |profile: &Profile, key: &str| {
        setup.pass(2 * HOUR);
        get(profile.cache(CacheKey::other(key), "x".repeat(2000)));
    };
    page(&other, "1");
    page(&me, "2");
    page(&me, "3");
    page(&me, "4");
    get(me.add_search("not part of the cache"));
    setup.pass(2 * HOUR);
    let has = |profile: &Profile, key: &str| {
        get(profile.cached(CacheKey::<String>::other(key))).is_some()
    };
    assert!(has(&other, "1"));
    page(&me, "5");
    assert!(get(store.cache_size()) <= 10_000);

    // One too much: down to nine tenths of the limit.
    page(&me, "6");
    assert!(!has(&me, "2") && !has(&me, "3"));
    assert!(has(&other, "1") && has(&me, "4") && has(&me, "5") && has(&me, "6"));
    assert_eq!(words(&me).len(), 1);

    for number in 0..300 {
        let store = store.clone().with_cache_limit(10_000_000);
        let key = CacheKey::other(&number.to_string());
        drop(store.profile(ME).cache(key, "x".repeat(10_000)));
    }
    assert!(file_size(&setup) > 2_000_000);
    get(store.clear_cache());
    assert_eq!(get(store.cache_size()), 0);
    assert!(file_size(&setup) < 100_000);
}

/// Of the cache, on the disk.
fn file_size(setup: &Setup) -> u64 {
    get(setup.store.cache.flush());
    let path = setup.dir.path().join("cache.db");
    std::fs::metadata(path).unwrap().len()
}

#[test]
fn everything_is_there_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path());
    let profile = store.profile(ME);
    // Nobody waits.
    drop(profile.save_queue(vec![5; 100_000], secs(3)));
    drop(profile.add_search("words"));
    drop((store, profile));
    let store = Store::open(dir.path());
    let profile = store.profile(ME);
    assert_eq!(get(profile.queue()).unwrap().data.len(), 100_000);
    assert_eq!(words(&profile).len(), 1);
}

fn an_episode(id: u64) -> Episode {
    Episode {
        id: EpisodeId(id),
        title: format!("Episode {id}").into(),
        artwork: Artwork::Remote("cover".into()),
        podcast: PodcastRef {
            id: PodcastId(7),
            title: "Podcast".into(),
            artwork: Artwork::Remote("of all".into()),
        },
        host: None,
        play_count: 1,
        mark: None,
        number: Some(3),
        published_at: 5,
        duration: secs(600),
        description: None,
        songs: vec![song(1)],
    }
}

#[test]
fn what_to_go_on_with_and_the_home_page_are_there_offline_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path());
    let profile = store.profile(ME);
    let section = HomeSection {
        title: "Made up".into(),
        content: HomeContent::Songs(vec![song(1)]),
    };
    let home = |kind| CacheKey::home(kind);
    drop(profile.cache(home(HomeKind::SimilarSongs), Some(section.clone())));
    drop(profile.cache(home(HomeKind::Today), None));
    drop(profile.cache_episodes(vec![an_episode(1)]));
    drop(profile.cache_playlist(playlist(1, [1, 2])));
    for episode in [1, 2] {
        drop(profile.save_episode(EpisodeId(episode), PodcastId(7), secs(60), secs(600)));
    }
    let origins = [Origin::Playlist(PlaylistId(1)), Origin::Album(AlbumId(1))];
    for origin in origins {
        drop(profile.save_list(origin, spot(1)));
    }
    drop((store, profile));

    let store = Store::open(dir.path());
    let profile = store.profile(ME);
    let cached = |kind| get(profile.cached(home(kind))).map(|cached| cached.value);
    assert_eq!(cached(HomeKind::SimilarSongs), Some(Some(section)));
    assert_eq!(cached(HomeKind::Today), Some(None));
    assert_eq!(cached(HomeKind::EpisodePicks), None);

    let mut episodes = get(profile.unfinished_episodes(9));
    episodes.sort_by_key(|one| one.progress.episode);
    let found: Vec<_> = episodes.into_iter().map(|one| one.episode).collect();
    assert_eq!(found, [Some(an_episode(1)), None]);
    let titles = get(profile.lists(9)).into_iter().map(|list| {
        let title = list.face.map(|face| face.title.to_string());
        (list.origin, title)
    });
    let titles: std::collections::HashMap<_, _> = titles.collect();
    assert_eq!(titles[&origins[0]].as_deref(), Some("Playlist"));
    assert_eq!(titles[&origins[1]], None);
    let others = store.profile(None).cached_episodes(vec![EpisodeId(1)]);
    assert!(get(others).is_empty());
}

#[test]
fn a_row_that_nobody_understands_is_left_out() {
    let setup = setup();
    let profile = setup.store.profile(ME);
    let known = Origin::Album(AlbumId(1));
    get(profile.save_list(known, spot(1)));
    get(profile.save_list(Origin::Album(AlbumId(2)), spot(2)));
    get(profile.run(|file, _| {
        file.execute(
            r#"UPDATE lists SET origin = '{"hologram":2}' WHERE number = 2"#,
            [],
        )
    }));
    let lists = get(profile.lists(1));
    assert_eq!(lists.len(), 1);
    assert_eq!(lists[0].origin, known);
}

#[test]
fn reading_goes_on_when_the_cache_cannot_be_written_or_is_damaged() {
    let setup = setup();
    let profile = setup.store.profile(ME);
    get(profile.cache_episodes(vec![an_episode(1)]));
    get(profile.save_episode(EpisodeId(1), PodcastId(7), secs(60), secs(600)));
    setup.pass(2 * HOUR);
    get(setup
        .store
        .cache
        .run(|file| file.execute_batch("PRAGMA query_only = ON")));
    assert_eq!(get(profile.cached_episodes(vec![EpisodeId(1)])).len(), 1);
    get(setup
        .store
        .cache
        .run(|file| file.execute_batch("PRAGMA query_only = OFF; DROP TABLE cache")));
    let unfinished = get(profile.unfinished_episodes(9));
    assert_eq!(unfinished.len(), 1);
    assert_eq!(unfinished[0].episode, None);
}

#[test]
fn a_damaged_cache_leaves_nothing_behind() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("cache.db"), [7; 10_000]).unwrap();
    let store = Store::open(dir.path());
    let profile = store.profile(ME);
    get(profile.cache(CacheKey::other("page"), 7));
    drop((store, profile));
    let files = std::fs::read_dir(dir.path()).unwrap();
    let mut names: Vec<_> = files.map(|file| file.unwrap().file_name()).collect();
    names.sort();
    assert_eq!(names, ["cache.db", "lapis.db"]);
}
