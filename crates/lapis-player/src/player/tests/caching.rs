use std::{fs, path::PathBuf};

use lapis_model::Trial;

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
    rig.play([1]);
    rig.hear(1.0);
    assert_eq!(backend.0.get().calls.len(), before);
    // Loudness is known without the service: -18 + 10.02 is brought to -14.
    let heard = rig.desk.heard();
    let expected = level(1) * 10f32.powf((-14.0 - (-18.0 + 10.0206)) / 20.0);
    assert!((heard[1000] - expected).abs() < 1e-3, "{}", heard[1000]);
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
    assert!(cache.find(SongId(1), Quality::ExHigh, 0).is_some());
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
