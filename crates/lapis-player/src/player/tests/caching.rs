use std::{fs, path::PathBuf};

use lapis_model::{Membership, Trial, UserId};

use super::*;

fn files(dir: &TempDir, extension: &str) -> Vec<PathBuf> {
    let files = fs::read_dir(dir.path()).unwrap();
    let files = files.map(|file| file.unwrap().path());
    files
        .filter(|path| path.extension().is_some_and(|ext| ext == extension))
        .collect()
}

/// Plays song 1 until it is in the cache.
fn fill(backend: &TestBackend, dir: &TempDir) {
    let rig = Setup::cached(backend, dir).start();
    rig.play([1]);
    rig.until("the file is kept", |core| core.is_kept());
}

fn stocked() -> (TestBackend, TempDir) {
    let backend = TestBackend::new();
    backend.sell(1, Quality::ExHigh, wav(level(1), RATE, 2.0));
    (backend, tempfile::tempdir().unwrap())
}

#[test]
fn a_cached_song_plays_without_a_question_and_offline() {
    let (backend, dir) = stocked();
    // 6 dB below the target: heard at half the level.
    backend.change(|shop| shop.gain = Some(-10.0206));
    fill(&backend, &dir);
    assert_eq!(files(&dir, "part").len(), 0);
    let before = backend.0.get().calls.len();
    backend.change(|shop| shop.offline = true);

    let rig = Setup::cached(&backend, &dir).start();
    rig.player.set_normalize(true);
    rig.play([1]);
    rig.hear(1.0);
    assert_eq!(backend.0.get().calls.len(), before);
    // Loudness is known without the service: -18 + 10.02 is brought to -14.
    let heard = rig.desk.heard();
    let expected = level(1) * 10f32.powf((-14.0 - (-18.0 + 10.0206)) / 20.0);
    assert!((heard[1000] - expected).abs() < 1e-3, "{}", heard[1000]);
    // Before that, the length is an estimate.
    rig.until_open();
    let position = rig.player.position();
    assert_eq!(position.buffered, Duration::ZERO..Duration::from_secs(2));

    // Better than nothing, but only offline.
    rig.player.set_quality(Quality::Lossless);
    rig.until("the same file", |core| !core.is_switching());
    assert_eq!(
        rig.player.snapshot().stream.unwrap().quality,
        Quality::ExHigh
    );
    assert_eq!(backend.0.get().media(), [1, 1]);
}

#[test]
fn the_best_there_was_need_not_be_asked_for_again() {
    let (backend, dir) = stocked();
    let settings = Settings {
        quality: Quality::HiRes,
        ..Settings::default()
    };
    for _ in 0..2 {
        let rig = Setup {
            settings: settings.clone(),
            ..Setup::cached(&backend, &dir)
        }
        .start();
        rig.play([1]);
        rig.until("a cached file", |core| core.is_kept() || core.is_cached());
    }
    assert_eq!(backend.0.get().media(), [1]);
}

#[test]
fn another_account_asks_for_itself_but_does_not_load_the_file_again() {
    let (backend, dir) = stocked();
    let listener = |user, membership| {
        let user = UserId(user);
        Some(Listener { user, membership })
    };
    let setup = Setup {
        listener: listener(1, Membership::Vip),
        ..Setup::cached(&backend, &dir)
    };
    let rig = setup.start();
    rig.play([1]);
    rig.until("the file is kept", |core| core.is_kept());
    let loaded = backend.0.get().audio(1);

    // The same file with other rights.
    for (user, membership) in [(1, Membership::None), (2, Membership::Vip)] {
        rig.switch_to(listener(user, membership));
        rig.play([1]);
        rig.until("the cached file", |core| core.is_cached());
    }
    assert_eq!(backend.0.get().media(), [1, 1, 1]);
    assert_eq!(backend.0.get().audio(1), loaded);

    // Whoever is given an excerpt does not hear all of it.
    let trial = Trial {
        start: Duration::ZERO,
        end: Duration::from_secs(2),
    };
    backend.change(|shop| shop.trial = Some(trial));
    rig.switch_to(listener(3, Membership::None));
    rig.play([1]);
    rig.until_playing();
    assert_eq!(rig.player.snapshot().stream.unwrap().trial, Some(trial));

    // Nor does anybody offline who never had it.
    backend.change(|shop| shop.offline = true);
    rig.switch_to(listener(4, Membership::Svip));
    rig.play([1]);
    rig.until_failed(ErrorKind::Offline);
    rig.switch_to(listener(1, Membership::Vip));
    rig.play([1]);
    rig.until("the cached file", |core| core.is_cached());
}

#[test]
fn what_was_loaded_ahead_is_asked_for_again_when_the_membership_changes() {
    let rig = Rig::with_songs(1..=3);
    rig.play(1..=3);
    rig.until_next_is(2);
    let listener = Listener {
        user: UserId(1),
        membership: Membership::Vip,
    };
    rig.player.set_listener(Some(listener));
    rig.until_next_is(2);
    assert_eq!(rig.backend.0.get().media(), [1, 2, 2]);
    // The current one is not disturbed.
    rig.hear(0.5);
    assert_eq!(songs(&rig.desk.heard()), [1]);
}

#[test]
fn the_cache_can_be_emptied_while_it_is_used() {
    let dir = tempfile::tempdir().unwrap();
    let backend = TestBackend::new();
    let rig = Setup::cached(&backend, &dir).start();
    rig.sell(1..=3, 2.0);
    let one = wav(0.0, RATE, 2.0).len() as u64;
    for song in 1..=3 {
        rig.play([song]);
        rig.until("the file is kept", |core| core.is_kept());
    }
    assert_eq!(block_on(rig.player.cache_size()), 3 * one);
    // Decoders may hold on to the songs before for a moment.
    let until = |size, left: &dyn Fn() -> u64| {
        let start = std::time::Instant::now();
        while left() != size {
            assert!(start.elapsed() < Duration::from_secs(20));
        }
    };
    until(2 * one, &|| block_on(rig.player.set_cache_limit(2 * one)));
    // The one that plays stays.
    until(one, &|| block_on(rig.player.clear_cache()));
    assert_eq!(files(&dir, "audio").len(), 1);
    assert_eq!(files(&dir, "json").len(), 1);
    rig.hear(1.0);
    assert!(rig.desk.has_heard(3));

    // Nobody has to wait for it. What plays goes once something else is loaded.
    drop(rig.player.set_cache_limit(0));
    until(0, &|| {
        rig.play([1]);
        rig.play([2]);
        block_on(rig.player.cache_size())
    });
    assert_eq!(files(&dir, "audio").len(), 0);
    assert_eq!(block_on(Rig::with_songs([]).player.cache_size()), 0);
}

#[test]
fn a_size_that_cannot_be_true_takes_up_no_room() {
    let (backend, dir) = stocked();
    for size in [u64::MAX, 3 << 30] {
        backend.change(|shop| shop.size = Some(size));
        let rig = Setup::cached(&backend, &dir).start();
        rig.play([1]);
        rig.until_failed(ErrorKind::Protocol);
    }
    // Too much for the memory, where there is no cache.
    backend.change(|shop| shop.size = Some(1 << 30));
    let setup = Setup {
        backend,
        ..Setup::default()
    };
    let rig = setup.start();
    rig.play([1]);
    rig.until_failed(ErrorKind::Storage);
}

#[test]
fn a_damaged_file_in_the_cache_is_loaded_again() {
    let (backend, dir) = stocked();
    fill(&backend, &dir);
    let file = files(&dir, "audio").remove(0);
    let size = fs::metadata(&file).unwrap().len();
    fs::write(&file, vec![0; size as usize]).unwrap();

    let rig = Setup::cached(&backend, &dir).start();
    rig.play([1]);
    rig.hear(1.0);
    assert_eq!(songs(&rig.desk.heard()), [1]);
    rig.until("the new file is kept", |core| core.is_kept());
    let good = md5(&fs::read(&file).unwrap());
    assert!(file.to_str().unwrap().contains(&good));
    assert_eq!(backend.0.get().media(), [1, 1]);
}

#[test]
fn what_arrives_damaged_is_not_kept() {
    let (backend, dir) = stocked();
    // Damaged where the decoder does not mind.
    backend.change(|shop| shop.replaced.insert(1));
    let rig = Setup::cached(&backend, &dir).start();
    rig.play([1]);
    rig.hear(1.0);
    rig.until("all of the file", |core| core.is_complete());
    drop(rig);
    assert_eq!(files(&dir, "audio").len(), 0);
    // A decoder may have held on to it for a moment.
    let start = std::time::Instant::now();
    while !files(&dir, "part").is_empty() {
        assert!(start.elapsed() < Duration::from_secs(20));
        thread::yield_now();
    }
    assert_eq!(files(&dir, "audio").len(), 0);
}

#[test]
fn an_excerpt_is_not_kept_as_the_song() {
    let (backend, dir) = stocked();
    let trial = Trial {
        start: Duration::from_secs(30),
        end: Duration::from_secs(32),
    };
    backend.change(|shop| shop.trial = Some(trial));
    let rig = Setup::cached(&backend, &dir).start();
    rig.player.set_mode(PlayMode::Sequence);
    rig.play([1]);
    rig.hear(0.5);
    let snapshot = rig.player.snapshot();
    assert_eq!(snapshot.stream.unwrap().trial, Some(trial));
    rig.desk.allow(Duration::from_secs(5));
    rig.until_state(PlayState::Paused);
    drop(rig);
    assert_eq!(files(&dir, "audio").len(), 0);
}

#[test]
fn half_a_file_is_gone_after_the_next_start() {
    let (backend, dir) = stocked();
    fill(&backend, &dir);
    let leftover = dir.path().join("99-0.part");
    let orphan = dir.path().join("2-exhigh-00.json");
    let nameless = dir.path().join("3-exhigh-00.audio");
    let other = dir.path().join("readme.txt");
    for file in [&leftover, &orphan, &nameless, &other] {
        fs::write(file, "x").unwrap();
    }
    let cache = Cache::new(CacheConfig::new(dir.path()));
    cache.prepare();
    assert!(!leftover.exists() && !orphan.exists() && !nameless.exists());
    assert!(other.exists());
    let found = cache.find(track(1), Quality::ExHigh, None, 0);
    assert!(found.is_some());
}

#[test]
fn a_disk_that_cannot_be_written_does_not_stop_the_music() {
    let (backend, dir) = stocked();
    // A file where the directory should be.
    let path = dir.path().join("taken");
    fs::write(&path, "x").unwrap();
    let rig = Setup {
        cache: Some(CacheConfig::new(path)),
        ..Setup::cached(&backend, &dir)
    }
    .start();
    rig.play([1]);
    rig.hear(1.0);
    assert_eq!(songs(&rig.desk.heard()), [1]);
}
