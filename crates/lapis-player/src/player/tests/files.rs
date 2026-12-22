use std::{fs, path::PathBuf};

use lapis_audio::{FileSource, Part};
use lapis_model::{Error, FileId, PlayEnd, PlayEvent, Result};

use super::*;
use crate::LocalFile;

/// A music library that is a folder. Songs are numbered; several may be in one
/// file.
struct Folder {
    dir: TempDir,
    songs: Vec<(u64, &'static str, Part, Option<SongId>)>,
}

impl Folder {
    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }
}

impl LocalFiles for Folder {
    fn open(&self, id: FileId) -> Result<LocalFile> {
        let gone = || Error::new(ErrorKind::NotFound, "no such file");
        let song = self.songs.iter().find(|song| song.0 == id.0);
        let (_, name, part, song) = *song.ok_or_else(gone)?;
        let source = FileSource::open(self.path(name)).map_err(|_| gone())?;
        Ok(LocalFile {
            source: Arc::new(source),
            part,
            duration: None,
            bitrate: 3_072_000,
            gain: None,
            peak: None,
            song,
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

fn rig(folder: Folder) -> Rig {
    Setup {
        files: Some(Arc::new(folder)),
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
    let folder = Folder {
        dir: tempfile::tempdir().unwrap(),
        songs: vec![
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
        ],
    };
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
fn files_of_one_album_do_not_fade_over() {
    for names in [["one", "one"], ["one", "other"], ["", ""]] {
        let whole = Part::default();
        let folder = Folder {
            dir: tempfile::tempdir().unwrap(),
            songs: vec![(1, "1.wav", whole, None), (2, "2.wav", whole, None)],
        };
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
