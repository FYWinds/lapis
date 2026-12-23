use std::{error::Error, path::Path, thread, time::Instant};

use lapis_model::{
    EpisodeId, Origin, PlayMode, PlayState, PlaylistId, PodcastId, Scene, SessionEnd, SongId, Track,
};
use lapis_player::{
    LocalFile, Part,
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
    engine.keep_episode(&spot);
    engine.leave_episode(&spot, None);
    assert!(block_on(engine.profile().unfinished_episodes(1))?.is_empty());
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
fn the_queue_only_goes_when_the_service_says_so() -> Outcome {
    let dir = tempfile::tempdir()?;
    let backend = as_scene(lapis_fixtures::Scene::SignedOut);
    let engine = open(dir.path(), &backend)?;
    let track = play(&engine)?;
    backend.set_scene(lapis_fixtures::Scene::Usual);
    let me = backend.me().ok_or("nobody")?;
    let _ = block_on(engine.change(Change::SignedIn(me.clone())));
    assert_eq!(current(&engine), Some(track));
    assert_eq!(engine.player().snapshot().state, PlayState::Playing);

    // It belongs to the account now, also at the next start.
    Engine::close(engine);
    let engine = open(dir.path(), &backend)?;
    assert_eq!(current(&engine), Some(track));
    let _ = block_on(engine.change(Change::Ended(SessionEnd::default())));
    assert_eq!(engine.account(), None);
    assert_eq!(current(&engine), Some(track));
    until("the downloads stop", || engine.downloads().state().held);

    let _ = block_on(engine.change(Change::SignedIn(me)));
    engine.player().next();
    until("another song", || current(&engine) != Some(track));
    let end = SessionEnd {
        clear_queue: true,
        ..SessionEnd::default()
    };
    let _ = block_on(engine.change(Change::Ended(end)));
    // What there was when nobody was signed in.
    assert_eq!(current(&engine), Some(track));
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
    let measuring = measured()?.measuring.ok_or("it is known already")?;
    block_on(measuring.recv())?;
    // Both speakers play it at half of full scale, which is -6 LUFS.
    let gain = measured()?.gain.ok_or("no gain")?;
    assert!((gain - -12.0).abs() < 0.1, "{gain}");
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
    let engine = open(dir.path(), &as_scene(lapis_fixtures::Scene::Usual))?;
    let songs = lapis_fixtures::picks(SongId(100_000), 30).songs;
    let songs = songs
        .into_iter()
        .filter(|song| song.access.keeps >= Some(Quality::ExHigh));
    // A long one takes its time.
    let song = songs.min_by_key(|song| song.duration).ok_or("no song")?;
    let track = Track::Song(song.id);
    let ask = || block_on(engine.download(vec![Item::Song(song.clone())], Quality::Standard));
    ask()?;
    until("a file", || engine.file_of(track).is_some());

    // With whether the user wants it, and whether the service still gives it.
    for (is_wanted, is_given) in [(false, true), (true, false), (true, true)] {
        engine
            .preferences()
            .update(|settings| settings.downloads.upgrade_played = is_wanted);
        // It would only go on otherwise.
        play(&engine)?;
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
        // It goes on quietly until somebody asks for the song.
        ask()?;
        let is_coming = !engine.downloads().state().jobs.is_empty();
        assert_eq!(is_coming, is_wanted && is_given);
    }
    Ok(())
}
