use std::{fs, path::PathBuf};

use lapis_audio::{ByteSource, FileSource, Loudness, Part};
use lapis_model::{
    Block, Error, FileId, Membership, PlayEnd, PlayEvent, Playability, Result, UserId,
};

use super::*;
use crate::LocalFile;

/// A music library that is a folder. Songs are numbered; several may be in one
/// file.
struct Folder {
    dir: TempDir,
    songs: Vec<(u64, &'static str, Part, Option<SongId>)>,
    downloads: Mutex<Vec<(u64, &'static str)>>,
}

impl Folder {
    fn new(songs: Vec<(u64, &'static str, Part, Option<SongId>)>) -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            songs,
            downloads: Mutex::default(),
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

    fn has_download(&self, track: Track) -> bool {
        let downloads = self.downloads.lock().unwrap();
        downloads.iter().any(|(id, _)| *id == number(track))
    }

    fn open_download(&self, track: Track) -> Result<LocalFile> {
        let downloads = self.downloads.lock().unwrap();
        let download = downloads.iter().find(|(id, _)| *id == number(track));
        let (_, name) = *download.ok_or_else(gone)?;
        Ok(LocalFile {
            quality: Some(Quality::Higher),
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
        downloads: vec![(1, "1.wav"), (2, "spoilt.wav"), (3, "gone.wav")].into(),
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
    rig.player.play(list, Some(0), source()).unwrap();
    rig.until_playing();
    let stream = rig.player.snapshot().stream.unwrap();
    assert_eq!(stream.quality, Quality::Higher);
    // There is nothing better on this machine, and no reason to say so.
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
    folder.downloads.lock().unwrap().push((2, "2.wav"));
    rig.player.downloads_changed();
    rig.until_next_is(2);
    folder.downloads.lock().unwrap().clear();
    rig.player.downloads_changed();
    rig.until_next_is(3);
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

    fn has_download(&self, _: Track) -> bool {
        false
    }

    fn open_download(&self, _: Track) -> Result<LocalFile> {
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
    // Taken for a song of -9 LUFS, on the way to -14.
    let is_near = |sample: f32, level: f32| (sample - level).abs() < 2e-3;
    let heard = rig.desk.heard();
    assert!(is_near(heard[heard.len() - 1], level(5) * gain(-5.0)));

    files.answer(-12.0);
    files.answer(-17.0);
    rig.until("both are known", |core| core.loudness() == [-12.0, -17.0]);
    rig.desk.allow(Duration::from_secs(10));
    rig.desk.until_silent();
    let heard = rig.desk.heard();
    assert!(is_near(
        heard[4 * RATE as usize - 500],
        level(5) * gain(-2.0)
    ));
    assert!(is_near(heard[heard.len() - 500], level(2) * gain(3.0)));
    let mut steps = heard[..4 * RATE as usize - 500].windows(2);
    assert!(steps.all(|pair| (pair[1] - pair[0]).abs() < 1e-4));
}
