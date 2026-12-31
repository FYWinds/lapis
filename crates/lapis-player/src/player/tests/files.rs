use std::{fs, path::PathBuf};

use lapis_audio::{ByteSource, FileSource, Loudness, Part};
use lapis_model::{
    Block, Error, FileId, Membership, PlayEnd, PlayEvent, Playability, Result, Trial, UserId,
};

use super::*;
use crate::{LocalFile, testing::Shop};

/// A music library in a folder. Songs are identified by number, and one file can
/// contain several.
struct Folder {
    dir: TempDir,
    songs: Vec<(u64, &'static str, Part, Option<SongId>)>,
    /// Local files of songs from the service.
    copies: Mutex<Vec<(u64, &'static str, Quality)>>,
}

impl Folder {
    fn new(songs: Vec<(u64, &'static str, Part, Option<SongId>)>) -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            songs,
            copies: Mutex::default(),
        }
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
            ..self.load(name)?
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
    // One file with two songs of one second each.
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

    // Only the song with a catalog match was reported, and nothing was requested.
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
    // The service does not provide the first and the last song.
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
    // The service has no version of this song, and that is not shown as an error.
    rig.player.set_quality(Quality::HiRes);
    rig.until("the same file", |core| !core.is_switching());

    // Songs whose files cannot be played are streamed instead.
    rig.until_next_is(2);
    rig.until("the song to be streamed", |core| core.is_next_open());
    rig.desk.allow(Duration::from_secs(60));
    rig.until_state(PlayState::Paused);
    assert_eq!(rig.song(), 3);
    rig.desk.until_silent();
    assert_eq!(songs(&rig.desk.heard()), [7, 2, 3]);
    // A song is requested twice if the quality was changed after the first time.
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

/// Song 1 has a local file, which has the level of song 7.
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

    // The service is not asked either if it has nothing better for this account.
    let mut song = details(1, 0);
    song.access.hears = Some(Quality::ExHigh);
    rig.player.learn([&song]);
    rig.player.set_quality(Quality::HiRes);
    rig.until("the same file", |core| !core.is_switching());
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
    // The stand-in ID is used for the audio, but the file belongs to song 1.
    let mut song = details(1, 0);
    song.access.stand_in = Some(SongId(2));
    rig.player.learn([&song]);
    rig.play([1]);
    assert_eq!(plays_in(&rig), Quality::ExHigh);
    assert_eq!(rig.backend.0.get().media(), [2]);
    rig.until("the complete file", |_| !better.lock().unwrap().is_empty());
    rig.player.pause();
    rig.player.resume();
    rig.hear(0.5);
    assert_eq!(songs(&rig.desk.heard()), [2]);
    let better = better.lock().unwrap();
    let [better] = &better[..] else {
        panic!("expected exactly one callback");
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
    type Change = fn(&mut Shop);
    let cases: [Change; 2] = [offline, trial];
    for change in cases {
        let rig = with_a_copy(Quality::Standard, Setup::default());
        rig.backend.change(change);
        rig.play([1]);
        assert_eq!(plays_in(&rig), Quality::Standard);
        assert_eq!(rig.backend.0.get().media(), [1]);
    }
}

#[test]
fn a_file_takes_over_when_the_network_does_not_do() {
    // The service does not respond.
    let rig = with_a_copy(Quality::Standard, Setup::default());
    rig.backend.change(|shop| shop.held.insert(1));
    rig.play([1]);
    rig.clock.sleep_over(Duration::from_secs(4));
    assert_eq!(plays_in(&rig), Quality::Standard);

    // The transfer stops in the middle.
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
    // The file continues from that position.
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
    let told_of = rig.heard.clone();
    // Clone the list: a failing assertion must not poison the lock.
    let heard = || told_of.lock().unwrap().clone();
    let told = |track, seconds| Heard {
        track,
        listened: seconds * second,
        duration: 2 * second,
    };
    let list = [file(1).into(), file(2).into(), track(3).into()];
    rig.player.play(list, Some(0), library()).unwrap();
    rig.until_playing();
    rig.pass(second);
    rig.player.next();
    rig.until_playing();
    rig.pass(2 * second);
    rig.player.next();
    assert_eq!(heard(), [told(file(1), 1), told(track(55), 2)]);

    // A quality change does not start a new play.
    rig.until_playing();
    rig.pass(3 * second);
    rig.player.set_quality(Quality::HiRes);
    rig.until("the response", |core| !core.is_switching());
    rig.pass(second);
    // After a sign-in, the rest counts for the new listener.
    let listener = Listener {
        user: UserId(1),
        membership: Membership::None,
    };
    rig.player.set_listener(Some(listener));
    assert_eq!(heard()[2..], [told(track(3), 4)]);
    rig.pass(5 * second);
    let backend = rig.backend.clone();
    let reports = backend.0.get().reports.len();
    drop(rig);
    assert_eq!(heard()[3..], [told(track(3), 5)]);
    assert_eq!(backend.0.get().reports.len(), reports);
}

/// Does not measure anything itself: the test sets the loudness.
struct Measuring {
    folder: Folder,
    /// For the file first, then for the streamed song.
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

/// The measured loudness arrives after playback has started: for a file while it
/// is playing, and for a song without loudness information once it is fully
/// loaded.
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
    rig.until("both to be measured", |_| {
        files.answers.lock().unwrap().len() == 2
    });
    let gain = |db: f32| 10f32.powf(db / 20.0);
    // Assumed to have -9 LUFS and normalized to -16.
    let is_near = |sample: f32, level: f32| (sample - level).abs() < 2e-3;
    let heard = rig.desk.heard();
    assert!(is_near(heard[heard.len() - 1], level(5) * gain(-7.0)));

    files.answer(-12.0);
    files.answer(-17.0);
    rig.until("both results", |core| core.loudness() == [-12.0, -17.0]);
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

#[test]
fn a_file_can_be_measured_before_its_preview() {
    let folder = Folder::new(vec![(1, "1.wav", Part::default(), None)]);
    fs::write(folder.path("1.wav"), wav(level(5), RATE, 8.0)).unwrap();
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
    rig.player.prepare_preview(file(1));
    rig.until("the file to be measured", |_| {
        files.answers.lock().unwrap().len() == 1
    });
    // It arrives after the file has been opened.
    rig.settle();
    files.answer(-12.0);
    rig.settle();
    let preview = rig.player.preview(file(1), PreviewStart::Beginning);
    rig.desk.allow(Duration::from_millis(100));
    rig.until("the preview", |core| {
        core.preview_state(preview.number) == Some(PreviewState::Playing)
    });
    rig.hear(1.0);
    let expected = level(5) * 10f32.powf(-4.0 / 20.0);
    let heard = *rig.desk.heard().last().unwrap();
    assert!((heard - expected).abs() < 2e-3, "{heard}");
}
