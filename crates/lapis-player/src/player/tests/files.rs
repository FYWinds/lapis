use std::{fs, path::PathBuf};

use lapis_audio::{ByteSource, FileSource, Loudness, Part};
use lapis_model::{
    Block, Error, FileId, Membership, PlayEnd, PlayEvent, Playability, Result, Trial, UserId,
};

use super::*;
use crate::{LocalFile, testing::Shop};

/// A music library that is a folder. Songs are numbered; several may be in one
/// file.
struct Folder {
    dir: TempDir,
    songs: Vec<(u64, &'static str, Part, Option<SongId>)>,
    /// Of songs of the service.
    copies: Mutex<Vec<(u64, &'static str, Quality)>>,
    /// How loud the files are said to be, in LUFS.
    loud: Vec<(u64, f32)>,
}

impl Folder {
    fn new(songs: Vec<(u64, &'static str, Part, Option<SongId>)>) -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            songs,
            copies: Mutex::default(),
            loud: Vec::new(),
        }
    }

    fn loudness_of(&self, id: u64) -> Option<f32> {
        let mut loud = self.loud.iter();
        loud.find(|loud| loud.0 == id).map(|loud| loud.1)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn load(&self, name: &str) -> Result<LocalFile> {
        let source = FileSource::open(self.path(name)).map_err(|_| gone())?;
        Ok(LocalFile {
            source: Arc::new(source),
            part: Part::default(),
            duration: None,
            bitrate: 3_072_000,
            quality: None,
            gain: None,
            peak: None,
            measuring: None,
            song: None,
        })
    }
}

fn gone() -> Error {
    Error::new(ErrorKind::NotFound, "no such file")
}

impl LocalFiles for Folder {
    fn open(&self, id: FileId) -> Result<LocalFile> {
        let song = self.songs.iter().find(|song| song.0 == id.0);
        let (_, name, part, song) = *song.ok_or_else(gone)?;
        Ok(LocalFile {
            part,
            song,
            gain: self.loudness_of(id.0).map(|loudness| -18.0 - loudness),
            peak: Some(0.5),
            ..self.load(name)?
        })
    }

    fn loudness(&self, track: Track) -> Option<Loudness> {
        let song = self.songs.iter().find(|song| song.0 == number(track))?;
        let integrated = self.loudness_of(song.0)?;
        (song.2 == Part::default()).then_some(Loudness {
            integrated,
            peak: Some(0.5),
        })
    }

    fn has_file(&self, track: Track) -> bool {
        let copies = self.copies.lock().unwrap();
        copies.iter().any(|(id, ..)| *id == number(track))
    }

    fn open_file(&self, track: Track) -> Result<LocalFile> {
        let copies = self.copies.lock().unwrap();
        let copy = copies.iter().find(|(id, ..)| *id == number(track));
        let (_, name, quality) = *copy.ok_or_else(gone)?;
        Ok(LocalFile {
            quality: Some(quality),
            ..self.load(name)?
        })
    }
}

fn file(id: u64) -> Track {
    Track::File(FileId(id))
}

fn library() -> Source {
    Source {
        origin: Origin::Local,
        name: "local music".into(),
        scene: Scene::Elsewhere,
    }
}

fn rig(folder: impl Into<Arc<Folder>>) -> Rig {
    Setup {
        files: Some(folder.into()),
        ..Setup::default()
    }
    .start()
}

#[test]
fn files_of_the_user_play_without_the_service() {
    // One file with two songs, a second each.
    let mut both = wav(level(5), RATE, 2.0);
    let half = 44 + SECOND as usize;
    both.truncate(half);
    both.extend(&wav(level(6), RATE, 1.0)[44..]);
    let folder = Folder::new(vec![
        (
            1,
            "both.wav",
            Part {
                start: Duration::ZERO,
                end: Some(Duration::from_secs(1)),
            },
            Some(SongId(55)),
        ),
        (
            2,
            "both.wav",
            Part {
                start: Duration::from_secs(1),
                end: None,
            },
            None,
        ),
        (3, "gone.wav", Part::default(), Some(SongId(57))),
        (4, "last.wav", Part::default(), None),
    ]);
    fs::write(folder.path("both.wav"), both).unwrap();
    fs::write(folder.path("last.wav"), wav(level(7), RATE, 1.0)).unwrap();
    let rig = rig(folder);
    rig.player.set_mode(PlayMode::Sequence);
    let list = (1..=4).map(|id| file(id).into());
    rig.player.play(list, Some(0), library()).unwrap();
    rig.until_next_is(2);
    let stream = rig.player.snapshot().stream.unwrap();
    assert_eq!(
        (stream.quality, stream.bitrate),
        (Quality::HiRes, 3_072_000)
    );
    let position = rig.player.position();
    assert_eq!(position.length, Some(Duration::from_secs(1)));
    assert_eq!(position.buffered.end, Duration::from_secs(1));

    rig.desk.allow(Duration::from_secs(60));
    rig.until_failed(ErrorKind::NotFound);
    assert_eq!(rig.song(), 3);
    rig.desk.until_silent();
    let heard = rig.desk.heard();
    assert_eq!(songs(&heard), [5, 6]);
    assert!(heard.iter().all(|sample| *sample != 0.0));
    assert!(heard.len().abs_diff(2 * RATE as usize) <= 2);
    rig.clock.sleep_over(Duration::from_secs(1));
    rig.until_state(PlayState::Paused);
    rig.desk.until_silent();
    assert_eq!(songs(&rig.desk.heard()), [5, 6, 7]);

    // Only the one that others know was reported, and nothing was asked.
    assert_eq!(rig.calls(), []);
    let reports = rig.backend.0.get().reports.clone();
    let [start, end] = &reports[..] else {
        panic!("{reports:#?}");
    };
    assert_eq!((start.track, start.from_file), (track(55), true));
    assert_eq!(start.event, PlayEvent::Started);
    assert_eq!(start.duration, Duration::from_secs(1));
    let why = match end.event {
        PlayEvent::Ended { why, .. } => Some(why),
        PlayEvent::Started => None,
    };
    assert_eq!((end.track, why), (track(55), Some(PlayEnd::Finished)));
}

#[test]
fn what_was_downloaded_plays_from_there() {
    let folder = Folder {
        copies: vec![
            (1, "1.wav", Quality::Higher),
            (2, "spoilt.wav", Quality::ExHigh),
            (3, "gone.wav", Quality::ExHigh),
        ]
        .into(),
        ..Folder::new(Vec::new())
    };
    fs::write(folder.path("1.wav"), wav(level(7), RATE, 1.0)).unwrap();
    fs::write(folder.path("spoilt.wav"), [1; 5000]).unwrap();
    let rig = rig(folder);
    rig.sell(1..=4, 1.0);
    rig.player.set_mode(PlayMode::Sequence);
    // The service would not give the first one, and not the last one either.
    let list = (1..=4).map(|id| Candidate {
        track: track(id),
        play: match id {
            1 | 4 => Some(Playability::Blocked(Block::DownloadOnly)),
            _ => None,
        },
        podcast: None,
    });
    let mut song = details(1, 0);
    song.access.play = Playability::Blocked(Block::DownloadOnly);
    rig.player.learn([&song]);
    rig.player.play(list, Some(0), source()).unwrap();
    rig.until_playing();
    let stream = rig.player.snapshot().stream.unwrap();
    assert_eq!(stream.quality, Quality::Higher);
    // The service has nothing at all of it, and there is no reason to say so.
    rig.player.set_quality(Quality::HiRes);
    rig.until("the same file", |core| !core.is_switching());

    // The files that are of no use are loaded.
    rig.until_next_is(2);
    rig.until("the song is loaded instead", |core| core.is_next_open());
    rig.desk.allow(Duration::from_secs(60));
    rig.until_state(PlayState::Paused);
    assert_eq!(rig.song(), 3);
    rig.desk.until_silent();
    assert_eq!(songs(&rig.desk.heard()), [7, 2, 3]);
    // Twice if the other quality was wanted after that.
    let mut asked = rig.backend.0.get().media();
    asked.dedup();
    assert_eq!(asked, [2, 3]);

    rig.backend
        .0
        .until("the reports", |shop| shop.reports.len() >= 6);
    let reports = rig.backend.0.get().reports.clone();
    let started = reports.iter().filter(|r| r.event == PlayEvent::Started);
    let started: Vec<_> = started.map(|r| (r.track, r.from_file)).collect();
    assert_eq!(
        started,
        [(track(1), true), (track(2), false), (track(3), false)]
    );
}

#[test]
fn a_song_comes_up_once_it_is_downloaded() {
    let folder = Arc::new(Folder::new(Vec::new()));
    fs::write(folder.path("2.wav"), wav(level(7), RATE, 1.0)).unwrap();
    let rig = rig(folder.clone());
    rig.sell(1..=3, 1.0);
    rig.play(1..=3);
    let mut song = details(2, 0);
    song.access.play = Playability::Blocked(Block::DownloadOnly);
    rig.player.learn([&song]);
    rig.until_next_is(3);
    let copy = (2, "2.wav", Quality::Standard);
    folder.copies.lock().unwrap().push(copy);
    rig.player.files_changed();
    rig.until_next_is(2);
    folder.copies.lock().unwrap().clear();
    rig.player.files_changed();
    rig.until_next_is(3);
}

/// Song 1 is on this machine and sounds like 7 there.
fn with_a_copy(quality: Quality, setup: Setup) -> Rig {
    let folder = Folder {
        copies: vec![(1, "1.wav", quality)].into(),
        ..Folder::new(Vec::new())
    };
    fs::write(folder.path("1.wav"), wav(level(7), RATE, 2.0)).unwrap();
    let rig = Setup {
        files: Some(Arc::new(folder)),
        ..setup
    }
    .start();
    rig.sell(1..=2, 2.0);
    rig
}

fn plays_in(rig: &Rig) -> Quality {
    rig.until_playing();
    rig.player.snapshot().stream.unwrap().quality
}

#[test]
fn a_file_that_is_good_enough_plays_without_a_question() {
    let rig = with_a_copy(Quality::ExHigh, Setup::default());
    rig.play([1]);
    assert_eq!(plays_in(&rig), Quality::ExHigh);
    assert!(rig.backend.0.get().media().is_empty());

    // Nor is there one when the service has nothing better for this account.
    let mut song = details(1, 0);
    song.access.hears = Some(Quality::ExHigh);
    rig.player.learn([&song]);
    rig.player.set_quality(Quality::HiRes);
    rig.until("the same file", |core| !core.is_switching());
    rig.play([1]);
    assert_eq!(plays_in(&rig), Quality::ExHigh);
    assert!(rig.backend.0.get().media().is_empty());
}

#[test]
fn a_better_quality_plays_in_place_of_the_file() {
    let better = Arc::new(Mutex::new(Vec::new()));
    let told = better.clone();
    let setup = Setup {
        on_better: Some(Box::new(move |better| told.lock().unwrap().push(better))),
        ..Setup::default()
    };
    let rig = with_a_copy(Quality::Standard, setup);
    // The other number is that of the sound, not of the file.
    let mut song = details(1, 0);
    song.access.stand_in = Some(SongId(2));
    rig.player.learn([&song]);
    rig.play([1]);
    assert_eq!(plays_in(&rig), Quality::ExHigh);
    assert_eq!(rig.backend.0.get().media(), [2]);
    rig.until("all of it", |_| !better.lock().unwrap().is_empty());
    rig.player.pause();
    rig.player.resume();
    rig.hear(0.5);
    assert_eq!(songs(&rig.desk.heard()), [2]);
    let better = better.lock().unwrap();
    let [better] = &better[..] else {
        panic!("it was told more than once");
    };
    let qualities = (better.file, better.quality);
    assert_eq!(qualities, (Quality::Standard, Quality::ExHigh));
    let sound = wav(level(2), RATE, 2.0);
    assert_eq!(better.track, track(1));
    assert_eq!(better.md5.as_deref(), Some(&*md5(&sound)));
    let mut bytes = vec![0; 1000];
    let count = better.read_at(500, &mut bytes).unwrap();
    assert_eq!(bytes[..count], sound[500..500 + count]);
}

#[test]
fn a_file_plays_when_nothing_better_comes() {
    let offline = |shop: &mut Shop| shop.offline = true;
    let trial = |shop: &mut Shop| {
        shop.trial = Some(Trial {
            start: Duration::ZERO,
            end: Duration::from_secs(1),
        });
    };
    let nothing = |_: &mut Shop| {};
    type Change = fn(&mut Shop);
    let cases: [(Quality, Change); 3] = [
        (Quality::Standard, offline),
        (Quality::Standard, trial),
        (Quality::ExHigh, nothing),
    ];
    for (quality, change) in cases {
        let mut setup = Setup::default();
        setup.settings.quality = Quality::HiRes;
        let rig = with_a_copy(quality, setup);
        rig.backend.change(change);
        rig.play([1]);
        assert_eq!(plays_in(&rig), quality);
        rig.hear(0.5);
        assert_eq!(songs(&rig.desk.heard()), [7]);
        assert_eq!(rig.backend.0.get().media(), [1]);
    }
}

#[test]
fn a_file_takes_over_when_the_network_does_not_do() {
    // It does not even answer.
    let rig = with_a_copy(Quality::Standard, Setup::default());
    rig.backend.change(|shop| shop.held.insert(1));
    rig.play([1]);
    rig.clock.sleep_over(Duration::from_secs(4));
    assert_eq!(plays_in(&rig), Quality::Standard);

    // Or stops in the middle.
    let rig = with_a_copy(Quality::Standard, Setup::default());
    rig.backend.change(|shop| shop.stop_at.insert(1, SECOND));
    rig.player.set_mode(PlayMode::Sequence);
    rig.play([1]);
    assert_eq!(plays_in(&rig), Quality::ExHigh);
    rig.backend.change(|shop| shop.offline = true);
    rig.desk.allow(Duration::from_secs(60));
    rig.clock.sleep_over(Duration::from_millis(500));
    rig.until_state(PlayState::Paused);
    rig.desk.until_silent();
    let heard = rig.desk.heard();
    assert_eq!(songs(&heard), [1, 7]);
    // From there on.
    let seconds = heard.iter().filter(|sample| **sample != 0.0).count() as f64 / f64::from(RATE);
    assert!((seconds - 2.0).abs() < 0.1, "{seconds}");
}

#[test]
fn everything_heard_is_told_to_the_statistics() {
    let second = Duration::from_secs(1);
    let folder = Folder::new(vec![
        (1, "1.wav", Part::default(), None),
        (2, "2.wav", Part::default(), Some(SongId(55))),
    ]);
    for song in 1..=2 {
        let path = folder.path(&format!("{song}.wav"));
        fs::write(path, wav(level(song), RATE, 2.0)).unwrap();
    }
    let rig = rig(folder);
    rig.sell([3], 2.0);
    let heard = rig.heard.clone();
    let told = |track, seconds| Heard {
        track,
        listened: seconds * second,
        duration: 2 * second,
    };
    let list = [file(1).into(), file(2).into(), track(3).into()];
    rig.player.play(list, Some(0), library()).unwrap();
    rig.until_playing();
    rig.clock.pass(second);
    rig.player.next();
    rig.until_playing();
    rig.clock.pass(2 * second);
    rig.player.next();
    assert_eq!(
        *heard.lock().unwrap(),
        [told(file(1), 1), told(track(55), 2)]
    );

    // In another quality it is still the same play.
    rig.until_playing();
    rig.clock.pass(3 * second);
    rig.player.set_quality(Quality::HiRes);
    rig.until("the answer", |core| !core.is_switching());
    rig.clock.pass(second);
    // Whoever signs in takes over the rest.
    let listener = Listener {
        user: UserId(1),
        membership: Membership::None,
    };
    rig.player.set_listener(Some(listener));
    assert_eq!(heard.lock().unwrap()[2..], [told(track(3), 4)]);
    rig.clock.pass(5 * second);
    let backend = rig.backend.clone();
    let reports = backend.0.get().reports.len();
    drop(rig);
    assert_eq!(heard.lock().unwrap()[3..], [told(track(3), 5)]);
    assert_eq!(backend.0.get().reports.len(), reports);
}

#[test]
fn files_of_one_album_do_not_fade_over() {
    for names in [["one", "one"], ["one", "other"], ["", ""]] {
        let whole = Part::default();
        let folder = Folder::new(vec![(1, "1.wav", whole, None), (2, "2.wav", whole, None)]);
        for song in 1..=2 {
            let path = folder.path(&format!("{song}.wav"));
            fs::write(path, wav(level(song), RATE, 2.0)).unwrap();
        }
        let rig = rig(folder);
        rig.player.set_fade(Fade {
            duration: Duration::from_millis(500),
            at_end: true,
            ..Fade::default()
        });
        rig.player.set_mode(PlayMode::Sequence);
        // Without numbers of the catalogue only the names tell them apart.
        let known = names.map(|name| {
            let mut song = details(0, 0);
            song.album.name = name.into();
            song
        });
        let known = known.iter().enumerate();
        let known = known.map(|(at, song)| (FileId(at as u64 + 1), song));
        rig.player.learn_files(known);
        let list = (1..=2).map(|id| file(id).into());
        rig.player.play(list, None, library()).unwrap();
        rig.until_next_is(2);
        rig.desk.allow(Duration::from_secs(60));
        rig.until_state(PlayState::Paused);
        rig.desk.until_silent();
        let seconds = rig.desk.heard().len() as f64 / f64::from(RATE);
        let expected = if names == ["one", "one"] { 4.0 } else { 3.5 };
        assert!((seconds - expected).abs() < 0.05, "{names:?}: {seconds}");
    }
}

/// Plays three files, the first two of one album, and tells by how many decibels
/// each was turned up or down: at its start and at its end.
fn turned(mode: PlayMode, second: Part) -> Vec<[f32; 2]> {
    let whole = Part::default();
    let mut folder = Folder::new(vec![
        (1, "1.wav", whole, None),
        (2, "2.wav", second, None),
        (3, "3.wav", whole, None),
    ]);
    folder.loud = vec![(1, -10.0), (2, -15.0), (3, -20.0)];
    for song in 1..=3 {
        let file = wav(level(9), RATE, 4.0);
        fs::write(folder.path(&format!("{song}.wav")), file).unwrap();
    }
    let rig = Setup {
        files: Some(Arc::new(folder)),
        settings: Settings::default(),
        ..Setup::default()
    }
    .start();
    let songs = ["one", "one", "other"].map(|name| {
        let mut song = details(0, 0);
        song.album.name = name.into();
        song
    });
    let known = songs.iter().zip(1..);
    let known = known.map(|(song, id)| (FileId(id), song));
    rig.player.learn_files(known);
    rig.player.set_mode(mode);
    let list = (1..=3).map(|id| file(id).into());
    rig.player.play(list, Some(0), library()).unwrap();
    let mut order = Vec::new();
    for _ in 1..3 {
        rig.until_playing();
        rig.until("the next one is ready", Core::is_next_open);
        order.push(rig.song());
        rig.desk.allow(Duration::from_secs(4));
        let last = order[order.len() - 1];
        rig.until("it plays", |core| now(&core.snapshot()) != last);
    }
    order.push(rig.song());
    rig.desk.allow(Duration::from_secs(4));
    // Shuffled, it would go on.
    rig.until("all is heard", |core| {
        rig.desk.is_done() || core.snapshot().state == PlayState::Paused
    });
    let heard = rig.desk.heard();
    let mut heard: Vec<_> = order
        .into_iter()
        .zip(heard.chunks(4 * RATE as usize))
        .map(|(song, heard)| {
            let db = |sample: f32| (20.0 * (sample / level(9)).log10() * 10.0).round() / 10.0;
            (song, [db(heard[500]), db(heard[4 * RATE as usize - 500])])
        })
        .collect();
    heard.sort_by_key(|(song, _)| *song);
    heard.into_iter().map(|(_, turned)| turned).collect()
}

#[test]
fn an_album_in_its_order_keeps_its_loud_and_quiet_songs() {
    let whole = Part::default();
    // The loudest one is brought to -14, and the other goes with it.
    let album = turned(PlayMode::Sequence, whole);
    assert_eq!(album, [[-4.0; 2], [-4.0; 2], [4.0; 2]]);
    // In another order each song is on its own.
    let alone = turned(PlayMode::Shuffle, whole);
    assert_eq!(alone, [[-6.0; 2], [-1.0; 2], [4.0; 2]]);
    // So it is when nobody can say how loud one of them is, but the music does
    // not jump.
    let part = Part {
        end: Some(Duration::from_secs(4)),
        ..whole
    };
    let unknown = turned(PlayMode::Sequence, part);
    assert_eq!([unknown[0], unknown[2]], [[-6.0; 2], [4.0; 2]]);
    let [start, end] = unknown[1];
    assert!((-6.0..-5.8).contains(&start) && end == -1.0, "{unknown:?}");
}

/// One that measures nothing by itself: the test says how loud it all is.
struct Measuring {
    folder: Folder,
    /// Of the file, then of what else is played.
    answers: Mutex<Vec<async_channel::Sender<Loudness>>>,
}

impl Measuring {
    fn ask(&self) -> async_channel::Receiver<Loudness> {
        let (answer, answered) = async_channel::bounded(1);
        self.answers.lock().unwrap().push(answer);
        answered
    }

    fn answer(&self, integrated: f32) {
        let answer = self.answers.lock().unwrap().remove(0);
        let peak = Some(0.5);
        answer.try_send(Loudness { integrated, peak }).unwrap();
    }
}

impl LocalFiles for Measuring {
    fn open(&self, id: FileId) -> Result<LocalFile> {
        Ok(LocalFile {
            measuring: Some(self.ask()),
            ..self.folder.open(id)?
        })
    }

    fn has_file(&self, _: Track) -> bool {
        false
    }

    fn open_file(&self, _: Track) -> Result<LocalFile> {
        Err(gone())
    }

    fn measure(&self, _: Arc<dyn ByteSource>) -> Option<async_channel::Receiver<Loudness>> {
        Some(self.ask())
    }
}

/// What is known of the loudness comes after the sound: of a file while it
/// plays, and of a song that the service says nothing about once all of it is
/// there.
#[test]
fn a_guess_at_the_loudness_makes_way_for_what_is_measured() {
    let folder = Folder::new(vec![(1, "1.wav", Part::default(), None)]);
    fs::write(folder.path("1.wav"), wav(level(5), RATE, 4.0)).unwrap();
    let files = Arc::new(Measuring {
        folder,
        answers: Mutex::default(),
    });
    let rig = Setup {
        files: Some(files.clone()),
        settings: Settings::default(),
        ..Setup::default()
    }
    .start();
    rig.sell([2], 1.0);
    rig.player.set_mode(PlayMode::Sequence);
    let list = [file(1).into(), track(2).into()];
    rig.player.play(list, Some(0), library()).unwrap();
    rig.until_next_is(2);
    rig.until("both are asked about", |_| {
        files.answers.lock().unwrap().len() == 2
    });
    let gain = |db: f32| 10f32.powf(db / 20.0);
    // Taken for a song of -9 LUFS, on the way to -16.
    let is_near = |sample: f32, level: f32| (sample - level).abs() < 2e-3;
    let heard = rig.desk.heard();
    assert!(is_near(heard[heard.len() - 1], level(5) * gain(-7.0)));

    files.answer(-12.0);
    files.answer(-17.0);
    rig.until("both are known", |core| core.loudness() == [-12.0, -17.0]);
    rig.desk.allow(Duration::from_secs(10));
    rig.desk.until_silent();
    let heard = rig.desk.heard();
    assert!(is_near(
        heard[4 * RATE as usize - 500],
        level(5) * gain(-4.0)
    ));
    assert!(is_near(heard[heard.len() - 500], level(2) * gain(1.0)));
    let mut steps = heard[..4 * RATE as usize - 500].windows(2);
    assert!(steps.all(|pair| (pair[1] - pair[0]).abs() < 1e-4));
}
