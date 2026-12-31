use std::{error::Error, os::windows::fs::OpenOptionsExt as _, path::Path, pin::pin};

use futures_lite::future::poll_once;
use lapis_model::{
    EpisodeId, Origin, PlayMode, PlayState, PlaylistId, PodcastId, Scene, SessionEnd, SongId, Track,
};
use lapis_player::{
    LocalFile, Part,
    queue::{Candidate, Section, Source as List},
};
use lapis_store::{Settings, settings::Output};

use super::{local::Files, *};

type Outcome = std::result::Result<(), Box<dyn Error>>;

/// Waits until a condition is met. Checks it again whenever `watch` reports a
/// change.
#[track_caller]
fn until(what: &str, mut watch: Watch, is: impl Fn() -> bool) {
    // Only a failure takes this long.
    const PATIENCE: Duration = Duration::from_secs(20);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build();
    let came = runtime.expect("a runtime with a timer").block_on(async {
        // The condition may be false again by the time this returns.
        let came = async {
            while !is() {
                assert!(watch.changed().await, "{what} can no longer happen");
            }
        };
        tokio::time::timeout(PATIENCE, came).await
    });
    assert!(came.is_ok(), "timed out waiting for {what}");
}

/// Waits until the current track plays. Only the start of it is played, so it
/// then stays there.
#[track_caller]
fn until_playing(engine: &Engine) {
    // Until a skip or a seek has taken effect, the state is the old one.
    engine.player().settle();
    until("playback", engine.player().watch(), || {
        engine.player().snapshot().state == PlayState::Playing
    });
}

fn pass(backend: &FakeBackend, time: Duration) {
    backend.silence().test_time().pass(time);
}

fn open(
    dir: &Path,
    backend: &Arc<FakeBackend>,
) -> std::result::Result<Arc<Engine>, Box<dyn Error>> {
    Ok(open_with_notices(dir, backend)?.0)
}

fn open_with_notices(
    dir: &Path,
    backend: &Arc<FakeBackend>,
) -> std::result::Result<(Arc<Engine>, Receiver<Notice>), Box<dyn Error>> {
    lapis_fixtures::answer_at_once();
    let source = Source::MadeUp {
        backend: backend.clone(),
        dir: dir.join("data"),
    };
    let Taken::Ours(ground) = Ground::take(&source)? else {
        return Err("the directory is locked".into());
    };
    let (engine, notices) = block_on(Engine::open(Arc::new(ground), source))?;
    Ok((Arc::new(engine), notices))
}

fn as_scene(scene: lapis_fixtures::Scene) -> Arc<FakeBackend> {
    let backend = Arc::<FakeBackend>::default();
    backend.set_scene(scene);
    backend
}

fn current(engine: &Engine) -> Option<Track> {
    let queue = engine.player().snapshot().queue;
    queue.current().map(|entry| entry.track)
}

const PLAYLIST: Origin = Origin::Playlist(PlaylistId(2));

/// Plays the start of the fourth of six songs, and listens to it for a while.
fn play(engine: &Engine, backend: &FakeBackend) -> std::result::Result<Track, Box<dyn Error>> {
    let songs = lapis_fixtures::picks(SongId(100_000), 6).songs;
    let track = Track::Song(songs[3].id);
    let source = List {
        origin: PLAYLIST,
        name: "通勤路上".into(),
        scene: Scene::Elsewhere,
    };
    let list: Vec<_> = songs.iter().map(Candidate::from).collect();
    engine
        .player()
        .play(list, Some(3), source)
        .map_err(|why| format!("{why:?}"))?;
    until_playing(engine);
    until("sound", backend.silence().watch(), || {
        !engine.player().position().at.is_zero()
    });
    pass(backend, Duration::from_millis(20));
    assert_eq!(current(engine), Some(track));
    Ok(track)
}

/// The listening time in the local statistics, in milliseconds.
fn heard(profile: &Profile) -> std::result::Result<u128, Box<dyn Error>> {
    let times = block_on(profile.listening_time(vec![0, i64::MAX]))?;
    Ok(times.iter().map(Duration::as_millis).sum())
}

#[test]
fn everything_is_there_at_the_next_start() -> Outcome {
    let dir = tempfile::tempdir()?;
    let backend = as_scene(lapis_fixtures::Scene::Usual);
    let engine = open(dir.path(), &backend)?;
    let track = play(&engine, &backend)?;
    engine.player().set_mode(PlayMode::LoopOne);
    engine
        .preferences()
        .update(|settings| settings.remembered.volume = 40);
    engine.keep_position();
    let at = engine.player().position().at;
    Engine::close(engine);

    let engine = open(dir.path(), &backend)?;
    let snapshot = engine.player().snapshot();
    assert_eq!(current(&engine), Some(track));
    assert_eq!(snapshot.state, PlayState::Paused);
    assert_eq!(snapshot.queue.mode(), PlayMode::LoopOne);
    assert_eq!(snapshot.queue.upcoming().count(), 5);
    assert_eq!(snapshot.settings.volume, 0.4);
    let is_near = |at: Duration| at.as_millis() <= engine.player().position().at.as_millis();
    assert!(is_near(at));
    // The song that was playing at shutdown is counted as well.
    assert!(heard(&engine.profile())? > 0);
    let lists = block_on(engine.profile().lists(5))?;
    let spot = lists.first().ok_or("no list")?;
    assert_eq!(spot.origin, PLAYLIST);
    assert_eq!((spot.spot.index, spot.spot.count), (3, 6));
    Ok(())
}

#[test]
fn everything_is_saved_before_windows_ends_the_process() -> Outcome {
    let dir = tempfile::tempdir()?;
    let backend = as_scene(lapis_fixtures::Scene::Usual);
    let engine = open(dir.path(), &backend)?;
    let track = play(&engine, &backend)?;
    engine
        .preferences()
        .update(|settings| settings.remembered.volume = 40);
    let at = engine.player().position().at;
    Engine::save_within(engine.clone(), Duration::from_secs(20));

    // The files as they are now. The engine is never closed in that case.
    let left = tempfile::tempdir()?;
    let data = left.path().join("data");
    std::fs::create_dir(&data)?;
    for file in ["lapis.db", "settings.toml"] {
        std::fs::copy(engine.dir().join(file), data.join(file))?;
    }
    let engine = open(left.path(), &backend)?;
    assert_eq!(current(&engine), Some(track));
    assert!(engine.player().position().at.as_millis() >= at.as_millis());
    assert_eq!(engine.player().snapshot().settings.volume, 0.4);
    assert!(heard(&engine.profile())? > 0);
    Ok(())
}

#[test]
fn the_volume_is_the_one_of_the_device_in_use() -> Outcome {
    const SPEAKERS: &str = "扬声器（板载声卡）";
    const HEADPHONES: &str = "耳机（HP-210）";
    let dir = tempfile::tempdir()?;
    let backend = as_scene(lapis_fixtures::Scene::Usual);
    let (engine, notices) = open_with_notices(dir.path(), &backend)?;
    let change = |change: fn(&mut Settings)| {
        engine.preferences().update(change);
        drop(engine.follow_settings());
    };
    let volume = |engine: &Engine| engine.preferences().get().remembered.volume;
    let is_changed = |name: &str, to| {
        let watch = engine.preferences().watch();
        until(name, watch, || volume(&engine) == to);
        drop(engine.follow_settings());
        let applied = engine.player().snapshot().settings.volume;
        assert_eq!(applied, f32::from(to) / 100.0);
        let notice = Notice::OutputChanged {
            device: name.into(),
            volume: Some(to),
            equalizer: None,
        };
        assert_eq!(block_on(notices.recv()), Ok(notice));
    };
    play(&engine, &backend)?;
    change(|settings| settings.remembered.volume = 60);
    change(|settings| {
        settings.sound.output = Some(Output {
            id: "headphones".into(),
            name: HEADPHONES.into(),
        });
    });
    until("the headphones", engine.player().watch(), || {
        let output = engine.player().snapshot().output;
        output.is_some_and(|output| &*output.name == HEADPHONES)
    });
    // They are new, so nothing has changed.
    assert_eq!(volume(&engine), 60);
    change(|settings| settings.remembered.volume = 25);
    let set_unplugged = |is_unplugged| {
        backend.silence().set_unplugged(is_unplugged);
        // The engine waits a moment for more changes.
        engine.player().settle();
        pass(&backend, Duration::from_secs(1));
    };
    set_unplugged(true);
    is_changed(SPEAKERS, 60);
    set_unplugged(false);
    is_changed(HEADPHONES, 25);
    assert!(notices.is_empty());
    Engine::close(engine);

    // Unplugged while the program was not running.
    backend.silence().set_unplugged(true);
    let (engine, notices) = open_with_notices(dir.path(), &backend)?;
    let watch = engine.preferences().watch();
    until("the volume of the speakers", watch, || {
        volume(&engine) == 60
    });
    play(&engine, &backend)?;
    assert!(notices.is_empty());
    Ok(())
}

#[test]
fn the_progress_through_a_shuffled_list_is_that_of_the_round() -> Outcome {
    let dir = tempfile::tempdir()?;
    let backend = as_scene(lapis_fixtures::Scene::Usual);
    let engine = open(dir.path(), &backend)?;
    engine.player().set_mode(PlayMode::Shuffle);
    let track = play(&engine, &backend)?;
    engine.keep_position();
    let lists = block_on(engine.profile().lists(5))?;
    let spot = lists.first().ok_or("no list")?.spot;
    assert_eq!((spot.index, spot.count, spot.shuffled), (0, 6, true));
    assert_eq!(spot.track, track);
    Ok(())
}

#[test]
fn a_list_that_was_played_through_cannot_be_resumed() -> Outcome {
    let is_saved = |engine: &Engine| -> std::result::Result<bool, Box<dyn Error>> {
        until_playing(engine);
        engine.keep_queue();
        engine.keep_position();
        Ok(!block_on(engine.profile().lists(5))?.is_empty())
    };
    for mode in [PlayMode::LoopAll, PlayMode::Shuffle] {
        let dir = tempfile::tempdir()?;
        let backend = as_scene(lapis_fixtures::Scene::Usual);
        let engine = open(dir.path(), &backend)?;
        engine.player().set_mode(mode);
        play(&engine, &backend)?;
        assert!(is_saved(&engine)?);
        while !engine.player().snapshot().queue.is_last() {
            engine.player().next();
            assert!(is_saved(&engine)?);
        }
        // The last seconds of the list.
        let length = engine.player().position().length.ok_or("no length")?;
        engine.player().seek(length - Duration::from_secs(10));
        assert!(!is_saved(&engine)?, "{mode:?}");
        // The next round.
        engine.player().next();
        assert!(!is_saved(&engine)?, "{mode:?}");
        Engine::close(engine);

        let engine = open(dir.path(), &backend)?;
        engine.player().resume();
        assert!(!is_saved(&engine)?, "{mode:?}");
        play(&engine, &backend)?;
        assert!(is_saved(&engine)?);
    }
    Ok(())
}

#[test]
fn an_episode_goes_on_where_it_was_left() -> Outcome {
    const LEFT: Duration = Duration::from_secs(120);
    let start = |engine: &Engine| -> std::result::Result<Duration, Box<dyn Error>> {
        let podcast = PodcastId(1);
        let episode = Candidate {
            track: Track::Episode(EpisodeId(10_122)),
            play: None,
            podcast: Some(podcast),
        };
        let source = List {
            origin: Origin::Podcast(podcast),
            name: "末班车不等人".into(),
            scene: Scene::Elsewhere,
        };
        engine
            .player()
            .play([episode], None, source)
            .map_err(|why| format!("{why:?}"))?;
        until_playing(engine);
        Ok(engine.player().position().at)
    };
    let dir = tempfile::tempdir()?;
    let backend = as_scene(lapis_fixtures::Scene::Usual);
    let engine = open(dir.path(), &backend)?;
    let me = backend.me().ok_or("no account")?;
    assert!(start(&engine)? < LEFT);
    engine.player().seek(LEFT);
    let spot = engine.episode_spot().ok_or("no episode")?;
    play(&engine, &backend)?;
    engine.leave_episode(&spot, None);
    assert!(start(&engine)? >= LEFT);

    // The position does not apply to another account.
    backend.set_scene(lapis_fixtures::Scene::SomebodyElse);
    let friend = backend.me().ok_or("no account")?;
    let _ = block_on(engine.change(Change::SignedIn(friend)));
    // Late updates for the account that is no longer signed in.
    engine.keep_episode(&spot);
    engine.leave_episode(&spot, None);
    assert!(block_on(engine.profile().unfinished_episodes(1))?.is_empty());
    assert!(start(&engine)? < LEFT);

    // The episode is current again, but paused, and is left like that.
    backend.set_scene(lapis_fixtures::Scene::Usual);
    let _ = block_on(engine.change(Change::SignedIn(me)));
    assert_eq!(engine.player().snapshot().state, PlayState::Paused);
    play(&engine, &backend)?;
    assert!(start(&engine)? >= LEFT);
    Engine::close(engine);

    let engine = open(dir.path(), &backend)?;
    play(&engine, &backend)?;
    assert!(start(&engine)? >= LEFT);
    Ok(())
}

#[test]
fn an_account_gets_its_own_queue_and_plays() -> Outcome {
    let dir = tempfile::tempdir()?;
    let backend = as_scene(lapis_fixtures::Scene::Usual);
    let engine = open(dir.path(), &backend)?;
    let me = backend.me().ok_or("no account")?;
    let mine = engine.profile();
    let track = play(&engine, &backend)?;
    let at = engine.player().position().at;

    backend.set_scene(lapis_fixtures::Scene::SomebodyElse);
    let friend = backend.me().ok_or("no account")?;
    let changed = block_on(engine.change(Change::SignedIn(friend.clone())));
    let new_account = Changed::Account {
        session_left: false,
    };
    assert_eq!(changed, new_account);
    assert_eq!(engine.account(), Some(friend));
    assert_eq!(current(&engine), None);
    assert!(heard(&mine)? > 0);
    assert_eq!(heard(&engine.profile())?, 0);

    // A late answer about the previous account.
    let late = block_on(engine.change(Change::Refreshed(me.clone())));
    assert_eq!(late, Changed::Nothing);

    let _ = block_on(engine.change(Change::SignedIn(me)));
    assert_eq!(current(&engine), Some(track));
    assert_eq!(engine.player().snapshot().state, PlayState::Paused);
    assert!(engine.player().position().at.as_millis() >= at.as_millis());
    Ok(())
}

#[test]
fn a_replaced_queue_is_kept_for_its_account() -> Outcome {
    let dir = tempfile::tempdir()?;
    let backend = as_scene(lapis_fixtures::Scene::Usual);
    let engine = open(dir.path(), &backend)?;
    let me = backend.me().ok_or("no account")?;
    let track = play(&engine, &backend)?;
    let queue = engine.player().snapshot().queue;
    let next = queue.upcoming().next().ok_or("no next song")?.track;
    engine.player().remove(Section::List, [next]);
    let at = engine.player().position().at;
    let other = Candidate::from(SongId(100_050));
    let search = List {
        origin: Origin::Search,
        name: "rain".into(),
        scene: Scene::Elsewhere,
    };
    let played = engine.player().play([other], None, search);
    assert_eq!(played, Ok(()));
    // Nothing has saved the queues yet.
    Engine::close(engine);

    let engine = open(dir.path(), &backend)?;
    backend.set_scene(lapis_fixtures::Scene::SomebodyElse);
    let friend = backend.me().ok_or("no account")?;
    let _ = block_on(engine.change(Change::SignedIn(friend)));
    assert!(block_on(engine.profile().past_queues())?.is_empty());
    backend.set_scene(lapis_fixtures::Scene::Usual);
    let _ = block_on(engine.change(Change::SignedIn(me)));

    let past = block_on(engine.profile().past_queues())?;
    let [past] = &past[..] else {
        return Err(format!("{past:?}").into());
    };
    let about = &past.about;
    assert_eq!((about.origin, &*about.name), (PLAYLIST, "通勤路上"));
    assert_eq!((about.track, about.index, about.count), (track, 3, 5));
    block_on(engine.restore_past_queue(past.id))?;
    assert_eq!(current(&engine), Some(track));
    let snapshot = engine.player().snapshot();
    assert_eq!(snapshot.state, PlayState::Paused);
    assert_eq!(snapshot.queue.upcoming().count(), 4);
    assert!(engine.player().position().at.as_millis() >= at.as_millis());
    // A single song is not worth keeping.
    engine.keep_queue();
    assert!(block_on(engine.profile().past_queues())?.is_empty());
    Ok(())
}

/// Replaces the queue with a list of two songs.
fn play_other(engine: &Engine) {
    let songs = [100_050, 100_051].map(|id| Candidate::from(SongId(id)));
    let search = List {
        origin: Origin::Search,
        name: "rain".into(),
        scene: Scene::Elsewhere,
    };
    let played = engine.player().play(songs, None, search);
    assert_eq!(played, Ok(()));
}

/// The origins and lengths of the queues that were replaced.
fn past(engine: &Engine) -> std::result::Result<Vec<(Origin, u32)>, Box<dyn Error>> {
    let past = block_on(engine.profile().past_queues())?;
    let past = past.into_iter().map(|it| (it.about.origin, it.about.count));
    Ok(past.collect())
}

#[test]
fn a_cleared_queue_can_be_restored_after_another_one() -> Outcome {
    let dir = tempfile::tempdir()?;
    let backend = as_scene(lapis_fixtures::Scene::Usual);
    let engine = open(dir.path(), &backend)?;
    let track = play(&engine, &backend)?;
    engine.player().clear(Section::List);
    play_other(&engine);
    Engine::close(engine);

    let engine = open(dir.path(), &backend)?;
    assert_eq!(past(&engine)?, [(PLAYLIST, 6)]);
    let id = block_on(engine.profile().past_queues())?[0].id;
    block_on(engine.restore_past_queue(id))?;
    assert_eq!(current(&engine), Some(track));
    let queue = engine.player().snapshot().queue;
    assert_eq!(queue.upcoming().count(), 5);
    Ok(())
}

#[test]
fn restoring_a_queue_keeps_a_newer_one_of_the_same_list() -> Outcome {
    let dir = tempfile::tempdir()?;
    let backend = as_scene(lapis_fixtures::Scene::Usual);
    let engine = open(dir.path(), &backend)?;
    let remove = |count| {
        let queue = engine.player().snapshot().queue;
        let tracks: Vec<_> = queue.upcoming().map(|entry| entry.track).collect();
        let _ = engine
            .player()
            .remove(Section::List, tracks.into_iter().take(count));
    };
    play(&engine, &backend)?;
    remove(1);
    play_other(&engine);
    remove(1);
    engine.keep_queue();
    assert_eq!(past(&engine)?, [(PLAYLIST, 5)]);
    let id = block_on(engine.profile().past_queues())?[0].id;

    play(&engine, &backend)?;
    remove(2);
    block_on(engine.restore_past_queue(id))?;
    assert_eq!(engine.player().snapshot().queue.upcoming().count(), 4);
    assert_eq!(past(&engine)?, [(PLAYLIST, 4)]);
    Ok(())
}

#[test]
fn a_queue_cannot_be_restored_for_another_account() -> Outcome {
    let dir = tempfile::tempdir()?;
    let backend = as_scene(lapis_fixtures::Scene::Usual);
    let engine = open(dir.path(), &backend)?;
    let me = backend.me().ok_or("no account")?;
    play(&engine, &backend)?;
    engine.player().clear(Section::List);
    play_other(&engine);
    backend.set_scene(lapis_fixtures::Scene::SomebodyElse);
    let friend = backend.me().ok_or("no account")?;
    // The queue was not saved before.
    let _ = block_on(engine.change(Change::SignedIn(friend)));
    engine.keep_queue();
    let replaced = block_on(engine.replaced_queues().recv())?;
    engine.undo_replace(replaced);
    assert_eq!(current(&engine), None);
    assert!(past(&engine)?.is_empty());

    backend.set_scene(lapis_fixtures::Scene::Usual);
    let _ = block_on(engine.change(Change::SignedIn(me)));
    assert_eq!(past(&engine)?, [(PLAYLIST, 6)]);
    Ok(())
}

#[test]
fn the_queue_only_goes_when_the_service_says_so() -> Outcome {
    let dir = tempfile::tempdir()?;
    let backend = as_scene(lapis_fixtures::Scene::SignedOut);
    let engine = open(dir.path(), &backend)?;
    let track = play(&engine, &backend)?;
    backend.set_scene(lapis_fixtures::Scene::Usual);
    let me = backend.me().ok_or("no account")?;
    let _ = block_on(engine.change(Change::SignedIn(me.clone())));
    assert_eq!(current(&engine), Some(track));
    assert_eq!(engine.player().snapshot().state, PlayState::Playing);

    // The queue now belongs to the account, also after a restart.
    Engine::close(engine);
    let engine = open(dir.path(), &backend)?;
    assert_eq!(current(&engine), Some(track));
    let _ = block_on(engine.change(Change::Ended(SessionEnd::default())));
    assert_eq!(engine.account(), None);
    assert_eq!(current(&engine), Some(track));
    until("the downloads to stop", engine.downloads().watch(), || {
        engine.downloads().state().held
    });

    let _ = block_on(engine.change(Change::SignedIn(me)));
    engine.player().next();
    until("another song", engine.player().watch(), || {
        current(&engine) != Some(track)
    });
    let end = SessionEnd {
        clear_queue: true,
        ..SessionEnd::default()
    };
    let _ = block_on(engine.change(Change::Ended(end)));
    // The queue from before the sign-in.
    assert_eq!(current(&engine), Some(track));
    Ok(())
}

/// A WAV file of the given length with a tone at half of full scale.
fn tone(seconds: u32) -> Vec<u8> {
    const RATE: u32 = 8000;
    let size = seconds * RATE * 2;
    let mut file = b"RIFF".to_vec();
    file.extend((36 + size).to_le_bytes());
    file.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    file.extend(RATE.to_le_bytes());
    file.extend((RATE * 2).to_le_bytes());
    file.extend(b"\x02\0\x10\0data");
    file.extend(size.to_le_bytes());
    let wave = [0i16, 11_585, 16_384, 11_585, 0, -11_585, -16_384, -11_585];
    let samples = wave.iter().cycle().take((seconds * RATE) as usize);
    file.extend(samples.flat_map(|sample| sample.to_le_bytes()));
    file
}

#[test]
fn files_play_as_loud_as_they_were_measured() -> Outcome {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("a.wav");
    std::fs::write(&path, tone(5))?;
    let engine = open(dir.path(), &as_scene(lapis_fixtures::Scene::Usual))?;
    let files = Files {
        library: engine.local.clone(),
        downloads: engine.downloads.clone(),
        meter: engine.meter.clone(),
    };
    let measured = || -> std::io::Result<LocalFile> {
        let file = LocalFile {
            source: Arc::new(lapis_files::AudioFile::open(&path)?),
            part: Part::default(),
            duration: None,
            bitrate: 0,
            quality: None,
            // What the file says about itself.
            gain: Some(7.0),
            peak: None,
            measuring: None,
            song: None,
        };
        Ok(files.measured(&path, file))
    };
    let measuring = measured()?.measuring.ok_or("already measured")?;
    block_on(measuring.recv())?;
    // Both speakers play the tone at half of full scale, which is -6 LUFS.
    let gain = measured()?.gain.ok_or("no gain")?;
    assert!((gain - -12.0).abs() < 0.1, "{gain}");
    Ok(())
}

#[test]
fn transfers_wait_for_the_network_and_for_an_account() -> Outcome {
    let dir = tempfile::tempdir()?;
    let backend = as_scene(lapis_fixtures::Scene::Usual);
    let engine = open(dir.path(), &backend)?;
    let me = backend.me().ok_or("no account")?;
    let held = || engine.downloads().state().held;
    let changes = || engine.downloads().watch();
    until("the downloads to start", changes(), || !held());

    engine.heard(&lapis_model::Error::new(ErrorKind::Offline, "made up"));
    engine.follow_network();
    until("the downloads to pause", changes(), held);
    let _ = block_on(engine.change(Change::SignOut));
    block_on(engine.ask(|it| it.playlist_tags()))?;
    engine.follow_network();
    // Downloads need an account as well as the network.
    let _ = block_on(
        engine
            .downloads()
            .add(Vec::new(), lapis_model::Quality::ExHigh),
    );
    assert!(held());
    let _ = block_on(engine.change(Change::SignedIn(me)));
    until("the downloads to resume", changes(), || !held());
    Ok(())
}

#[test]
fn another_device_means_nobody_is_signed_in() -> Outcome {
    let dir = tempfile::tempdir()?;
    let backend = as_scene(lapis_fixtures::Scene::Usual);
    let engine = open(dir.path(), &backend)?;
    let is_random = || engine.preferences().get().privacy.random_device;

    backend.trials().set_keeps_device(true);
    let failed = block_on(engine.change(Change::RandomDevice(true)));
    assert!(matches!(failed, Changed::Failed(_)));
    assert!(!is_random() && engine.account().is_some());

    backend.trials().set_keeps_device(false);
    let _ = block_on(engine.change(Change::RandomDevice(true)));
    assert!(is_random() && engine.account().is_none());
    Ok(())
}

#[test]
fn what_plays_better_takes_the_place_of_its_file_if_the_user_wants_that() -> Outcome {
    let dir = tempfile::tempdir()?;
    let backend = as_scene(lapis_fixtures::Scene::Usual);
    let engine = open(dir.path(), &backend)?;
    let songs = lapis_fixtures::picks(SongId(100_000), 30).songs;
    let songs = songs
        .into_iter()
        .filter(|song| song.access.keeps >= Some(Quality::ExHigh));
    let song = songs.min_by_key(|song| song.duration).ok_or("no song")?;
    let track = Track::Song(song.id);
    let ask = || block_on(engine.download(vec![Item::Song(song.clone())], Quality::Standard));
    ask()?;
    until("the file", engine.downloads().watch(), || {
        engine.file_of(track).is_some()
    });

    // Whether the user wants it, and whether the service still allows it.
    for (is_wanted, is_given) in [(false, true), (true, false), (true, true)] {
        engine
            .preferences()
            .update(|settings| settings.downloads.upgrade_played = is_wanted);
        // Play another song first. Otherwise this one would just continue.
        play(&engine, &backend)?;
        let source = List {
            origin: PLAYLIST,
            name: "通勤路上".into(),
            scene: Scene::Elsewhere,
        };
        let played = engine
            .player()
            .play([Candidate::from(&song)], Some(0), source);
        played.map_err(|why| format!("{why:?}"))?;
        let better = block_on(engine.better().recv())?;
        assert_eq!(better.file, Quality::Standard);
        assert_eq!(better.quality, Quality::ExHigh);
        let mut now = song.clone();
        if !is_given {
            now.access.keeps = None;
        }
        engine.keep_better(better, now);
        // The upgrade stays hidden until the song is requested.
        ask()?;
        let is_coming = !engine.downloads().state().jobs.is_empty();
        assert_eq!(is_coming, is_wanted && is_given);
    }
    Ok(())
}

/// Until the settings can be read, only the defaults are known. Using them could
/// bypass the user's proxy or sign them out.
#[test]
fn nothing_begins_before_the_settings_can_be_read() -> Outcome {
    let dir = tempfile::tempdir()?;
    let backend = as_scene(lapis_fixtures::Scene::Usual);
    let data = dir.path().join("data");
    std::fs::create_dir(&data)?;
    let file = data.join("settings.toml");
    std::fs::write(
        &file,
        "[privacy]\nrandom_device = true\n[proxy]\nmode = \"custom\"\nhost = \"proxy.example\"\n",
    )?;
    let somebody_reads = std::fs::File::options()
        .read(true)
        .share_mode(0)
        .open(&file)?;
    let Locked::Ours(ours) = lapis_disk::lock(&data)? else {
        return Err("the directory is locked".into());
    };
    let ground = Arc::new(Ground {
        preferences: Arc::new(Preferences::open_with(&data, Duration::ZERO)),
        dir: data.clone(),
        music: data.join("music"),
        _lock: ours,
    });
    let source = Source::MadeUp { backend, dir: data };
    let mut opening = pin!(Engine::open(ground.clone(), source));
    assert!(block_on(poll_once(&mut opening)).is_none());

    drop(somebody_reads);
    block_on(ground.preferences().flush())?;
    let (engine, _notices) = block_on(opening)?;
    let settings = lock(&engine.applied).settings.clone();
    assert!(settings.privacy.random_device);
    assert_eq!(settings.proxy.host.as_deref(), Some("proxy.example"));
    Ok(())
}
