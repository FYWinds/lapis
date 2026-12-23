use std::{error::Error, path::Path, thread, time::Instant};

use lapis_model::{
    EpisodeId, Origin, PlayMode, PlayState, PlaylistId, PodcastId, Scene, SessionEnd, SongId, Track,
};
use lapis_player::{
    LocalFile, LocalFiles,
    queue::{Candidate, Source as List},
};

use super::{local::Files, *};

type Outcome = std::result::Result<(), Box<dyn Error>>;

const PATIENCE: Duration = Duration::from_secs(20);

#[track_caller]
fn until(what: &str, is: impl Fn() -> bool) {
    let begun = Instant::now();
    while !is() {
        assert!(begun.elapsed() < PATIENCE, "never came: {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

fn open(
    dir: &Path,
    backend: &Arc<FakeBackend>,
) -> std::result::Result<Arc<Engine>, Box<dyn Error>> {
    let source = Source::MadeUp {
        backend: backend.clone(),
        dir: dir.join("data"),
    };
    let Taken::Ours(ground) = Ground::take(&source)? else {
        return Err("somebody has the directory".into());
    };
    let (engine, _notices) = block_on(Engine::open(Arc::new(ground), source))?;
    Ok(Arc::new(engine))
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

/// Plays the fourth of some songs until a bit of it was heard.
fn play(engine: &Engine) -> std::result::Result<Track, Box<dyn Error>> {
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
    until("sound", || {
        // More than is asked for later: records are in whole milliseconds.
        engine.player().position().at > Duration::from_millis(300)
    });
    assert_eq!(current(engine), Some(track));
    Ok(track)
}

/// In milliseconds, by the statistics of this machine.
fn heard(profile: &Profile) -> std::result::Result<u128, Box<dyn Error>> {
    let times = block_on(profile.listening_time(vec![0, i64::MAX]))?;
    Ok(times.iter().map(Duration::as_millis).sum())
}

#[test]
fn everything_is_there_at_the_next_start() -> Outcome {
    let dir = tempfile::tempdir()?;
    let backend = as_scene(lapis_fixtures::Scene::Usual);
    let engine = open(dir.path(), &backend)?;
    let track = play(&engine)?;
    engine.player().set_mode(PlayMode::LoopOne);
    engine
        .preferences()
        .update(|settings| settings.remembered.volume = 40);
    engine.keep_position();
    Engine::close(engine);

    let engine = open(dir.path(), &backend)?;
    let snapshot = engine.player().snapshot();
    assert_eq!(current(&engine), Some(track));
    assert_eq!(snapshot.state, PlayState::Paused);
    assert_eq!(snapshot.queue.mode(), PlayMode::LoopOne);
    assert_eq!(snapshot.queue.upcoming().count(), 5);
    assert_eq!(snapshot.settings.volume, 0.4);
    assert!(engine.player().position().at > Duration::from_millis(200));
    // The song that played at the end was heard as well.
    assert!(heard(&engine.profile())? > 100);
    let lists = block_on(engine.profile().lists(5))?;
    let spot = lists.first().ok_or("no list")?;
    assert_eq!(spot.origin, PLAYLIST);
    assert_eq!((spot.spot.index, spot.spot.count), (3, 6));

    // How far the list has come is still known.
    engine.player().next();
    engine.player().resume();
    until("the next start", || {
        engine.player().snapshot().state == PlayState::Playing
    });
    engine.keep_position();
    let lists = block_on(engine.profile().lists(5))?;
    assert_eq!(lists.first().map(|list| list.spot.index), Some(4));
    Ok(())
}

#[test]
fn a_list_that_is_over_is_not_gone_on_with() -> Outcome {
    let dir = tempfile::tempdir()?;
    let engine = open(dir.path(), &as_scene(lapis_fixtures::Scene::Usual))?;
    play(&engine)?;
    let player = engine.player();
    player.set_mode(PlayMode::Sequence);
    player.next();
    player.next();
    let is_last = || player.snapshot().queue.place() == Some((5, 6));
    let plays = || player.snapshot().state == PlayState::Playing;
    until("the last song", || {
        is_last() && plays() && player.position().length.is_some()
    });
    engine.keep_position();
    assert_eq!(block_on(engine.profile().lists(5))?.len(), 1);

    let end = player.position().length.ok_or("no length")?;
    player.seek(end - Duration::from_secs(8));
    until("the end", || {
        plays() && player.position().at > end - Duration::from_secs(9)
    });
    engine.keep_position();
    assert!(block_on(engine.profile().lists(5))?.is_empty());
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
        until("the episode", || {
            engine.player().snapshot().state == PlayState::Playing
        });
        Ok(engine.player().position().at)
    };
    let dir = tempfile::tempdir()?;
    let backend = as_scene(lapis_fixtures::Scene::Usual);
    let engine = open(dir.path(), &backend)?;
    let me = backend.me().ok_or("nobody")?;
    assert!(start(&engine)? < LEFT);
    engine.player().seek(LEFT);
    until("the place", || engine.player().position().at >= LEFT);
    let spot = engine.episode_spot().ok_or("no episode")?;
    play(&engine)?;
    engine.leave_episode(&spot, None);
    assert!(start(&engine)? >= LEFT);

    // Nobody else goes on there.
    backend.set_scene(lapis_fixtures::Scene::SomebodyElse);
    let friend = backend.me().ok_or("nobody")?;
    let _ = block_on(engine.change(Change::SignedIn(friend)));
    // Late news about somebody who is no longer there.
    engine.leave_episode(&spot, None);
    assert!(start(&engine)? < LEFT);

    // It is the current one again, does not play, and is left like that.
    backend.set_scene(lapis_fixtures::Scene::Usual);
    let _ = block_on(engine.change(Change::SignedIn(me)));
    assert_eq!(engine.player().snapshot().state, PlayState::Paused);
    play(&engine)?;
    assert!(start(&engine)? >= LEFT);
    Engine::close(engine);

    let engine = open(dir.path(), &backend)?;
    play(&engine)?;
    assert!(start(&engine)? >= LEFT);
    Ok(())
}

#[test]
fn an_account_gets_its_own_queue_and_plays() -> Outcome {
    let dir = tempfile::tempdir()?;
    let backend = as_scene(lapis_fixtures::Scene::Usual);
    let engine = open(dir.path(), &backend)?;
    let me = backend.me().ok_or("nobody")?;
    let mine = engine.profile();
    let track = play(&engine)?;

    backend.set_scene(lapis_fixtures::Scene::SomebodyElse);
    let friend = backend.me().ok_or("nobody")?;
    let changed = block_on(engine.change(Change::SignedIn(friend.clone())));
    let new_account = Changed::Account {
        session_left: false,
    };
    assert_eq!(changed, new_account);
    assert_eq!(engine.account(), Some(friend));
    assert_eq!(current(&engine), None);
    let mine = heard(&mine)?;
    assert!(mine > 100, "{mine}");
    assert_eq!(heard(&engine.profile())?, 0);

    // An answer about who was there before.
    let late = block_on(engine.change(Change::Refreshed(me.clone())));
    assert_eq!(late, Changed::Nothing);

    let _ = block_on(engine.change(Change::SignedIn(me)));
    assert_eq!(current(&engine), Some(track));
    assert_eq!(engine.player().snapshot().state, PlayState::Paused);
    assert!(engine.player().position().at > Duration::from_millis(200));
    Ok(())
}

#[test]
fn signing_in_goes_on_with_what_plays() -> Outcome {
    let dir = tempfile::tempdir()?;
    let backend = as_scene(lapis_fixtures::Scene::SignedOut);
    let engine = open(dir.path(), &backend)?;
    assert_eq!(engine.account(), None);
    let track = play(&engine)?;

    backend.set_scene(lapis_fixtures::Scene::Usual);
    let me = backend.me().ok_or("nobody")?;
    let _ = block_on(engine.change(Change::SignedIn(me)));
    assert_eq!(current(&engine), Some(track));
    assert_eq!(engine.player().snapshot().state, PlayState::Playing);

    // The queue belongs to the account now, also at the next start.
    Engine::close(engine);
    let engine = open(dir.path(), &backend)?;
    assert_eq!(current(&engine), Some(track));
    Ok(())
}

#[test]
fn the_service_decides_whether_the_queue_goes() -> Outcome {
    let dir = tempfile::tempdir()?;
    let backend = as_scene(lapis_fixtures::Scene::Usual);
    let engine = open(dir.path(), &backend)?;
    let me = backend.me().ok_or("nobody")?;
    let track = play(&engine)?;
    let _ = block_on(engine.change(Change::Ended(SessionEnd::default())));
    assert_eq!(engine.account(), None);
    assert_eq!(current(&engine), Some(track));
    until("the downloads stop", || engine.downloads().state().held);

    let _ = block_on(engine.change(Change::SignedIn(me)));
    let end = SessionEnd {
        clear_queue: true,
        ..SessionEnd::default()
    };
    let _ = block_on(engine.change(Change::Ended(end)));
    // What nobody was signed in for is still there from before.
    assert_eq!(current(&engine), Some(track));
    assert_eq!(engine.player().snapshot().state, PlayState::Paused);
    Ok(())
}

#[test]
fn the_player_goes_by_the_settings() -> Outcome {
    let dir = tempfile::tempdir()?;
    let engine = open(dir.path(), &as_scene(lapis_fixtures::Scene::Usual))?;
    engine.preferences().update(|settings| {
        settings.remembered.volume = 50;
        settings.remembered.podcast_speed = 1.5;
        settings.equalizer.enabled = true;
        settings.equalizer.gains.0[0] = 3.0;
    });
    assert!(engine.follow_settings().is_empty());
    let settings = engine.player().snapshot().settings;
    assert_eq!((settings.volume, settings.podcast_speed), (0.5, 1.5));
    assert_eq!(settings.equalizer.preamp, -3.0);

    engine
        .preferences()
        .update(|settings| settings.remembered.muted = true);
    drop(engine.follow_settings());
    assert_eq!(engine.player().snapshot().settings.volume, 0.0);
    Ok(())
}

/// A WAV file of so many seconds with a tone at half of full scale in it.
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
    let music = dir.path().join("music");
    std::fs::create_dir(&music)?;
    std::fs::write(music.join("a.wav"), tone(90))?;
    let engine = open(dir.path(), &as_scene(lapis_fixtures::Scene::Usual))?;
    block_on(engine.local().add_folder(&music))?;
    let is_there = || {
        engine.measure_files();
        let count = |file: &mut lapis_store::rusqlite::Connection| {
            file.query_row("SELECT count(*) FROM loudness", [], |row| row.get(0))
        };
        block_on(engine.store.database().run(count)).is_ok_and(|count: u32| count == 1)
    };
    until("the record of the file", is_there);

    let files = Files {
        library: engine.local.clone(),
        downloads: engine.downloads.clone(),
        meter: engine.meter.clone(),
    };
    let song = engine.local().state().songs.all()[0].clone();
    let file = files.open(song.id)?;
    assert!(file.measuring.is_none());
    // Both speakers play it at half of full scale, which is -6 LUFS.
    let gain = file.gain.ok_or("no gain")?;
    assert!((gain - -12.0).abs() < 0.1, "{gain}");
    assert!((file.peak.ok_or("no peak")? - 0.5).abs() < 0.01);
    let known = files.loudness(Track::File(song.id)).ok_or("unknown")?;
    assert!((known.integrated - -6.0).abs() < 0.1, "{known:?}");
    // It counts for more than what the file says.
    let claims = LocalFile {
        gain: Some(7.0),
        ..file
    };
    assert_eq!(files.measured(&song.path, claims).gain, Some(gain));
    Ok(())
}

#[test]
fn a_second_one_leaves_the_directory_alone() -> Outcome {
    let dir = tempfile::tempdir()?;
    let source = Source::MadeUp {
        backend: Arc::default(),
        dir: dir.path().join("data"),
    };
    let first = Ground::take(&source)?;
    assert!(matches!(first, Taken::Ours(_)));
    let second = Ground::take(&source)?;
    assert!(matches!(second, Taken::Running(at) if at == dir.path().join("data")));
    drop(first);
    assert!(matches!(Ground::take(&source)?, Taken::Ours(_)));
    Ok(())
}

#[test]
fn transfers_wait_for_the_network_and_for_an_account() -> Outcome {
    let dir = tempfile::tempdir()?;
    let backend = as_scene(lapis_fixtures::Scene::Usual);
    let engine = open(dir.path(), &backend)?;
    let me = backend.me().ok_or("nobody")?;
    let held = || engine.downloads().state().held;
    until("somebody to load for", || !held());

    engine.heard(&lapis_model::Error::new(ErrorKind::Offline, "made up"));
    engine.follow_network();
    until("a pause", held);
    let _ = block_on(engine.change(Change::SignOut));
    block_on(engine.ask(|it| it.playlist_tags()))?;
    engine.follow_network();
    // The network alone is not enough.
    let _ = block_on(
        engine
            .downloads()
            .add(Vec::new(), lapis_model::Quality::ExHigh),
    );
    assert!(held());
    let _ = block_on(engine.change(Change::SignedIn(me)));
    until("the way on", || !held());
    Ok(())
}

#[test]
fn another_device_means_nobody_is_signed_in() -> Outcome {
    let dir = tempfile::tempdir()?;
    let engine = open(dir.path(), &as_scene(lapis_fixtures::Scene::Usual))?;
    play(&engine)?;

    let _ = block_on(engine.change(Change::RandomDevice(true)));
    assert_eq!(engine.account(), None);
    assert_eq!(current(&engine), None);
    assert!(engine.preferences().get().privacy.random_device);
    Ok(())
}

#[test]
fn another_device_is_nothing_to_whoever_is_not_signed_in() -> Outcome {
    let dir = tempfile::tempdir()?;
    let backend = as_scene(lapis_fixtures::Scene::SignedOut);
    let engine = open(dir.path(), &backend)?;
    let track = play(&engine)?;
    let is_random = || engine.preferences().get().privacy.random_device;

    backend.trials().set_keeps_device(true);
    let failed = block_on(engine.change(Change::RandomDevice(true)));
    assert!(matches!(failed, Changed::Failed(_)));
    assert!(!is_random());

    backend.trials().set_keeps_device(false);
    let changed = block_on(engine.change(Change::RandomDevice(true)));
    assert_eq!(changed, Changed::Nothing);
    assert!(is_random());
    assert_eq!(current(&engine), Some(track));
    assert_eq!(engine.player().snapshot().state, PlayState::Playing);
    Ok(())
}

#[test]
fn another_signer_is_connected_only_once() -> Outcome {
    let dir = tempfile::tempdir()?;
    let engine = open(dir.path(), &as_scene(lapis_fixtures::Scene::Usual))?;
    let signing = lapis_store::settings::Signing {
        url: Some("http://127.0.0.1:7410".into()),
        token: lapis_store::settings::Secret::new("a-made-up-token"),
        extension: None,
    };
    let answer = engine.set_signing(signing.clone());
    assert_eq!(engine.preferences().get().signing, signing);
    // It would connect again if it saw a change.
    assert!(engine.follow_settings().is_empty());
    let status = block_on(answer)?;
    assert!(matches!(status, lapis_api::SigningStatus::Working(_)));
    Ok(())
}

#[test]
fn what_plays_better_takes_the_place_of_its_file_if_the_user_wants_that() -> Outcome {
    let dir = tempfile::tempdir()?;
    let engine = open(dir.path(), &as_scene(lapis_fixtures::Scene::Usual))?;
    let songs = lapis_fixtures::picks(SongId(100_000), 30).songs;
    let is_given = |song: &&Song| song.access.keeps >= Some(Quality::ExHigh);
    let mut songs = songs.iter().filter(is_given);
    let quality = |song: &Song| {
        let file = engine.file_of(Track::Song(song.id));
        file.map(|file| file.quality())
    };
    // With whether the user wants it, and whether the service still gives it.
    for (is_wanted, is_given) in [(false, true), (true, false), (true, true)] {
        let mut song = songs.next().ok_or("no such song")?.clone();
        let track = Track::Song(song.id);
        let items = vec![Item::Song(song.clone())];
        let added = block_on(engine.download(items, Quality::Standard))?;
        assert_eq!(added.jobs.len(), 1);
        until("a file", || quality(&song) == Some(Quality::Standard));

        engine
            .preferences()
            .update(|settings| settings.downloads.upgrade_played = is_wanted);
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
        assert_eq!((better.track, better.file), (track, Quality::Standard));
        assert_eq!(better.quality, Quality::ExHigh);
        if !is_given {
            song.access.keeps = None;
        }
        engine.keep_better(better, song.clone());
        // Everything it was told before this is done then.
        block_on(engine.downloads().add(Vec::new(), Quality::Standard))?;
        if is_wanted && is_given {
            until("a better file", || quality(&song) == Some(Quality::ExHigh));
        } else {
            thread::sleep(Duration::from_millis(500));
            assert_eq!(quality(&song), Some(Quality::Standard));
        }
        assert!(engine.downloads().state().jobs.is_empty());
    }
    Ok(())
}
