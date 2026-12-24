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
    rig.until("the file to be cached", |core| core.is_kept());
}

fn stocked() -> (TestBackend, TempDir) {
    let backend = TestBackend::new();
    backend.sell(1, Quality::ExHigh, wav(level(1), RATE, 2.0));
    (backend, tempfile::tempdir().unwrap())
}

#[test]
fn a_cached_song_plays_without_a_question_and_offline() {
    let (backend, dir) = stocked();
    fill(&backend, &dir);
    let before = backend.0.get().calls.len();
    backend.change(|shop| shop.offline = true);

    let rig = Setup::cached(&backend, &dir).start();
    rig.play([1]);
    rig.until_playing();
    assert_eq!(backend.0.get().calls.len(), before);
    drop(rig);

    // The service is asked for a better quality. Offline, the cached file is used.
    let mut setup = Setup::cached(&backend, &dir);
    setup.settings.quality = Quality::Lossless;
    let rig = setup.start();
    rig.play([1]);
    rig.until_playing();
    assert_eq!(backend.0.get().media(), [1, 1]);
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
    rig.until("the file to be cached", |core| core.is_kept());
    let loaded = backend.0.get().audio(1);

    // The same file for listeners with different rights.
    for (user, membership) in [(1, Membership::None), (2, Membership::Vip)] {
        rig.switch_to(listener(user, membership));
        rig.play([1]);
        rig.until("the cached file", |core| core.is_cached());
    }
    assert_eq!(backend.0.get().media(), [1, 1, 1]);
    assert_eq!(backend.0.get().audio(1), loaded);

    // A listener who only gets an excerpt must not hear the whole song.
    let trial = Trial {
        start: Duration::ZERO,
        end: Duration::from_secs(2),
    };
    backend.change(|shop| shop.trial = Some(trial));
    rig.switch_to(listener(3, Membership::None));
    rig.play([1]);
    rig.until_playing();
    assert_eq!(rig.player.snapshot().stream.unwrap().trial, Some(trial));

    // Offline, a listener who never had the song cannot play it.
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
    // The current song is not interrupted.
    rig.hear(0.5);
    assert_eq!(songs(&rig.desk.heard()), [1]);
}

#[test]
fn a_size_that_cannot_be_true_takes_up_no_room() {
    let (backend, dir) = stocked();
    backend.change(|shop| shop.size = Some(3 << 30));
    let rig = Setup::cached(&backend, &dir).start();
    rig.play([1]);
    rig.until_failed(ErrorKind::Protocol);
    // Without a cache, the file is too large for memory.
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
    rig.until("the new file to be cached", |core| core.is_kept());
    let good = md5(&fs::read(&file).unwrap());
    assert!(file.to_str().unwrap().contains(&good));
    assert_eq!(backend.0.get().media(), [1, 1]);
}

#[test]
fn what_arrives_damaged_is_not_kept() {
    let (backend, dir) = stocked();
    // The digest does not match, but the decoder does not notice.
    backend.change(|shop| shop.replaced.insert(1));
    let rig = Setup::cached(&backend, &dir).start();
    rig.play([1]);
    rig.hear(1.0);
    rig.until("the complete file", |core| core.is_complete());
    drop(rig);
    assert_eq!(files(&dir, "audio").len(), 0);
    // A decoder may keep the file open for a moment.
    until(
        || files(&dir, "part").is_empty(),
        || "the partial file to be deleted".into(),
    );
    assert_eq!(files(&dir, "audio").len(), 0);
}

#[test]
fn a_disk_that_cannot_be_written_does_not_stop_the_music() {
    let (backend, dir) = stocked();
    // There is a file where the directory should be.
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
