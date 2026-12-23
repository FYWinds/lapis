use std::{
    fs,
    path::Path,
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

use futures_lite::future::block_on;
use lapis_model::{
    CloudFile, Episode, EpisodeId, ErrorKind, Label, PodcastId, PodcastRef, SongId, UserId, UserRef,
};

use super::*;
use crate::{
    label::{NewTags, label},
    ncm::NcmFile,
    note::{Note, NoteKind},
    tags,
    testing::{self, PATIENCE, Service, md5, song},
};

const QUICK: Pace = Pace {
    retry: Duration::from_millis(1),
    outage: Duration::from_millis(100),
    regret: Duration::from_millis(100),
    settle: Duration::from_millis(50),
};

const COVER: &[u8] = b"\xFF\xD8\xFFcover";

struct Home {
    dir: tempfile::TempDir,
    service: Service,
    settings: DownloadSettings,
    cover: Bytes,
    downloads: Option<Downloads>,
}

impl Home {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut home = Self {
            settings: DownloadSettings::new(dir.path().join("music")),
            dir,
            service: Service::new(),
            cover: Bytes::from_static(COVER),
            downloads: None,
        };
        home.open();
        home
    }

    fn database(&self) -> Database {
        Database::open(self.dir.path().join("test.db"), [SCHEMA])
    }

    /// Again, if it is open.
    fn open(&mut self) {
        self.downloads = None;
        let service = Arc::new(self.service.clone());
        let cover = self.cover.clone();
        let config = DownloadsConfig {
            database: self.database(),
            sound: service.clone(),
            catalog: service.clone(),
            cloud: service,
            pictures: Arc::new(move |address| {
                assert!(
                    address.ends_with("40.jpg?imageView&enlarge=1&quality=100&thumbnail=640y640")
                );
                let cover = cover.clone();
                Box::pin(async { Ok(cover) })
            }),
            settings: self.settings.clone(),
        };
        self.downloads = Some(Downloads::build(config, QUICK));
        self.until("the records", |state| state.loaded);
    }

    fn downloads(&self) -> &Downloads {
        self.downloads.as_ref().unwrap()
    }

    /// The service has a file for a song, a different one for each.
    fn sell(&self, id: u64) -> Vec<u8> {
        let file = testing::mp3(60 + id as u32);
        let track = Track::Song(SongId(id));
        self.service
            .change(|shop| shop.files.insert(track, file.clone().into()));
        file
    }

    fn add(&self, ids: impl IntoIterator<Item = u64>) -> Vec<JobId> {
        let items = ids
            .into_iter()
            .map(|id| Item::Song(song(id, &format!("歌{id}"))));
        self.add_items(items.collect()).jobs
    }

    fn add_items(&self, items: Vec<Item>) -> Added {
        block_on(self.downloads().add(items, Quality::ExHigh)).unwrap()
    }

    #[track_caller]
    fn until(&self, what: &str, is: impl Fn(&DownloadsState) -> bool) -> Arc<DownloadsState> {
        let start = Instant::now();
        loop {
            let state = self.downloads().state();
            if is(&state) {
                return state;
            }
            assert!(start.elapsed() < PATIENCE, "never came: {what}: {state:?}");
            thread::sleep(Duration::from_millis(2));
        }
    }

    #[track_caller]
    fn done(&self, count: usize) -> Arc<DownloadsState> {
        self.until("the files", |state| {
            state.files().len() == count && state.jobs.is_empty()
        })
    }

    #[track_caller]
    fn failed(&self, job: JobId) -> Failure {
        let state = self.until("a failure", |state| {
            matches!(state_of(state, job), Some(JobState::Failed(_)))
        });
        match state_of(&state, job) {
            Some(JobState::Failed(failure)) => failure,
            _ => unreachable!(),
        }
    }

    /// Waits until this much of a song is here, and no more comes.
    #[track_caller]
    fn stopped_at(&self, job: JobId, place: u64) {
        let start = Instant::now();
        while self.downloads().progress().get(&job).map(|p| p.done) != Some(place) {
            assert!(start.elapsed() < PATIENCE, "never came to {place}");
            thread::sleep(Duration::from_millis(2));
        }
    }

    /// What is in the folder, with paths below it.
    fn files(&self) -> Vec<String> {
        let root = &self.settings.folder;
        let mut dirs = vec![root.clone()];
        let mut files = Vec::new();
        while let Some(dir) = dirs.pop() {
            for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
                match entry.path() {
                    path if path.is_dir() => dirs.push(path),
                    path => files.push(path.strip_prefix(root).unwrap().to_string_lossy().into()),
                }
            }
        }
        files.sort();
        files
    }
}

fn state_of(state: &DownloadsState, job: JobId) -> Option<JobState> {
    let mut jobs = state.jobs.iter();
    jobs.find(|other| other.id == job)
        .map(|job| job.state.clone())
}

fn track(id: u64) -> Track {
    Track::Song(SongId(id))
}

#[test]
fn a_song_arrives_with_everything_that_belongs_to_it() {
    let home = Home::new();
    let sound = home.sell(1);
    home.service.change(|shop| {
        shop.lyrics
            .insert(SongId(1), "{\"t\":0}\n[00:01.00]一\n".into());
        let label = Label {
            disc: "01".into(),
            artwork: 40,
            fee: 8,
            ..Label::default()
        };
        shop.labels.insert(track(1), label);
    });
    home.add([1]);
    let state = home.done(1);
    assert_eq!(home.files(), ["歌手 - 歌1.lrc", "歌手 - 歌1.mp3"]);
    let file = &state.files()[0];
    let bytes = fs::read(&file.path).unwrap();
    assert_eq!(file.size, bytes.len() as u64);
    assert_eq!(
        (file.gain, file.peak, file.sealed),
        (Some(-1.5), Some(0.5), false)
    );
    assert!(bytes.windows(sound.len()).any(|window| window == sound));
    let lyrics = fs::read(file.path.with_extension("lrc")).unwrap();
    assert_eq!(lyrics, "{\"t\":0}\n[00:01.00]一\n".as_bytes());

    let info = tags::read(&file.path).unwrap();
    assert_eq!(
        (&*info.tags.title, info.tags.number, info.tags.disc),
        ("歌1", 3, 1)
    );
    let note = Note::parse(&info.note.unwrap()).unwrap();
    let noted = note.song().unwrap();
    assert_eq!((noted.id, noted.md5), (SongId(1), Some(md5(&sound).into())));
    assert!(note.json.contains("\"bitrate\":320000") && note.json.contains("\"fee\":8"));
    assert!(!note.json.contains("privilege"));
    assert_eq!(tags::cover(&file.path).unwrap().unwrap(), COVER);

    // It is not loaded twice.
    let again = home.add_items(vec![Item::Song(song(1, "x"))]);
    assert_eq!((again.jobs.len(), again.already), (0, 1));
    let space = block_on(home.downloads().space()).unwrap();
    assert!(space.used == file.size && space.free < space.total);
}

#[test]
fn what_the_service_keeps_sealed_stays_sealed() {
    let mut home = Home::new();
    home.settings.subfolders = Subfolders::ArtistAlbum;
    home.downloads().set_settings(home.settings.clone());
    let sound = home.sell(1);
    home.service.change(|shop| {
        let label = Label {
            sealed: true,
            fee: 1,
            flag: 4,
            ..Label::default()
        };
        shop.labels.insert(track(1), label);
    });
    home.add([1]);
    let state = home.done(1);
    assert_eq!(home.files(), [r"VipSongsDownload\群星\专辑\歌手 - 歌1.ncm"]);
    assert!(state.files()[0].sealed && state.files()[0].format == tags::Format::Mp3);
    let file = NcmFile::open(&state.files()[0].path).unwrap();
    assert_eq!(file.cover().unwrap().unwrap(), COVER);
    let note = Note::parse(file.note().unwrap()).unwrap();
    assert!(
        note.json.ends_with("\"privilege\":{\"flag\":4}}"),
        "{}",
        note.json
    );
    // The sound has its tags, but not what is in front of it.
    let mut inside = vec![0; file.size() as usize];
    file.read_at(0, &mut inside).unwrap();
    assert!(inside.windows(sound.len()).any(|window| window == sound));
    let path = home.dir.path().join("inside.mp3");
    fs::write(&path, inside).unwrap();
    let info = tags::read(&path).unwrap();
    assert_eq!((&*info.tags.title, info.note), ("歌1", None));
    assert_eq!(tags::cover(&path).unwrap(), None);
}

#[test]
fn a_transfer_that_breaks_is_taken_up_where_it_was() {
    let home = Home::new();
    let sound = home.sell(1);
    let size = sound.len() as u64;
    home.service.change(|shop| {
        shop.break_at
            .insert(track(1), [0, 20_000, 20_000, 300_001].into());
    });
    home.add([1]);
    home.done(1);
    home.service.change(|shop| {
        let starts: Vec<_> = shop
            .ranges(track(1))
            .iter()
            .map(|range| range.start)
            .collect();
        assert_eq!(starts, [0, 0, 20_000, 20_000, 300_001]);
        assert!(shop.ranges(track(1)).iter().all(|range| range.end == size));
        assert_eq!(shop.asked(track(1)), 1);
        // Too often in the same place.
        shop.break_at.insert(track(2), [5000; 6].into());
    });
    home.sell(2);
    let job = home.add([2])[0];
    assert_eq!(home.failed(job).kind, FailureKind::Service);
    assert_eq!(home.files().len(), 2, "one song and a part of another");
    home.downloads().retry_all();
    home.done(2);
    // The address still works, and what was there was not loaded again.
    home.service.change(|shop| {
        assert_eq!(shop.asked(track(2)), 1);
        assert_eq!(shop.ranges(track(2)).last().unwrap().start, 5000);
    });
}

#[test]
fn an_address_that_stops_working_is_renewed() {
    let home = Home::new();
    home.sell(1);
    home.service.change(|shop| {
        shop.expired = 1;
        shop.break_at.insert(track(1), [40_000].into());
    });
    home.add([1]);
    home.done(1);
    home.service.change(|shop| {
        assert_eq!(shop.asked(track(1)), 2);
        shop.expired = u64::MAX;
    });
    home.sell(2);
    let job = home.add([2])[0];
    assert_eq!(home.failed(job).kind, FailureKind::Service);
}

#[test]
fn a_download_can_pause() {
    let home = Home::new();
    home.sell(1);
    home.sell(2);
    home.service.change(|shop| {
        shop.stop_at.insert(track(1), 100_000);
    });
    let jobs = home.add([1, 2]);
    home.stopped_at(jobs[0], 100_000);
    home.downloads().pause(vec![jobs[0]]);
    home.until("the pause", |state| {
        state_of(state, jobs[0]) == Some(JobState::Paused)
    });
    // The other one goes on.
    home.until("the other file", |state| state.files().len() == 1);
    home.service.change(|shop| shop.stop_at.clear());
    thread::sleep(Duration::from_millis(30));
    assert_eq!(home.downloads().progress()[&jobs[0]].done, 100_000);
    home.downloads().resume_all();
    home.done(2);
    home.service.change(|shop| {
        let starts: Vec<_> = shop
            .ranges(track(1))
            .iter()
            .map(|range| range.start)
            .collect();
        assert_eq!(starts, [0, 100_000]);
        assert_eq!(shop.asked(track(1)), 1);
    });
}

#[test]
fn a_download_goes_on_after_a_restart() {
    let mut home = Home::new();
    home.sell(1);
    home.service.change(|shop| {
        shop.stop_at.insert(track(1), 100_000);
    });
    let job = home.add([1])[0];
    home.stopped_at(job, 100_000);
    home.open();
    let state = home.downloads().state();
    assert_eq!(state_of(&state, job), Some(JobState::Paused));
    let progress = home.downloads().progress()[&job];
    assert_eq!((progress.done, progress.speed), (100_000, 0));
    home.service.change(|shop| shop.stop_at.clear());
    home.downloads().resume(vec![job]);
    home.done(1);
    home.service.change(|shop| {
        assert_eq!(shop.asked(track(1)), 2);
        assert_eq!(shop.ranges(track(1))[1].start, 100_000);
    });
    home.open();
    assert_eq!(home.downloads().state().files().len(), 1);
}

#[test]
fn another_file_after_a_restart_begins_anew() {
    let mut home = Home::new();
    home.sell(1);
    home.service.change(|shop| {
        shop.stop_at.insert(track(1), 100_000);
    });
    let job = home.add([1])[0];
    home.stopped_at(job, 100_000);
    home.open();
    // The same length, but not the same.
    home.service.change(|shop| {
        shop.stop_at.clear();
        let mut file = shop.files[&track(1)].to_vec();
        file[50_000] ^= 1;
        shop.files.insert(track(1), file.into());
    });
    home.downloads().resume_all();
    home.done(1);
    home.service
        .change(|shop| assert_eq!(shop.ranges(track(1))[1].start, 0));
}

#[test]
fn bytes_that_did_not_get_to_the_disk_are_loaded_again() {
    let mut home = Home::new();
    home.sell(1);
    home.service.change(|shop| {
        shop.stop_at.insert(track(1), 100_000);
    });
    let job = home.add([1])[0];
    home.stopped_at(job, 100_000);
    home.downloads = None;
    let part = home.settings.folder.join(format!(".lapis/{}.part", job.0));
    let file = fs::File::options().write(true).open(&part).unwrap();
    file.set_len(60_000).unwrap();
    drop(file);
    home.open();
    home.service.change(|shop| shop.stop_at.clear());
    home.downloads().resume_all();
    home.done(1);
    home.service
        .change(|shop| assert_eq!(shop.ranges(track(1))[1].start, 0));
}

#[test]
fn a_file_that_is_not_right_is_not_kept() {
    let mut home = Home::new();
    home.sell(1);
    let wrong = || Some("00".repeat(16));
    home.service.change(|shop| {
        shop.digests.insert(track(1), [wrong(), wrong()].into());
    });
    let job = home.add([1])[0];
    let failure = home.failed(job);
    assert_eq!(failure.kind, FailureKind::Damaged);
    assert!(home.files().iter().all(|file| file.starts_with(".lapis")));
    assert!(home.downloads().state().files().is_empty());

    // What was put together from two pieces gets a second chance.
    home.sell(2);
    home.service.change(|shop| {
        shop.stop_at.insert(track(2), 100_000);
    });
    let job = home.add([2])[0];
    home.stopped_at(job, 100_000);
    home.downloads().pause(vec![job]);
    home.until("the pause", |state| {
        state_of(state, job) == Some(JobState::Paused)
    });
    home.downloads = None;
    let part = home.settings.folder.join(format!(".lapis/{}.part", job.0));
    let mut bytes = fs::read(&part).unwrap();
    bytes[5000] ^= 1;
    fs::write(&part, bytes).unwrap();
    home.open();
    home.service.change(|shop| shop.stop_at.clear());
    home.downloads().resume(vec![job]);
    home.until("the file", |state| state.files().len() == 1);
    home.service.change(|shop| {
        let starts: Vec<_> = shop
            .ranges(track(2))
            .iter()
            .map(|range| range.start)
            .collect();
        assert_eq!(starts, [0, 100_000, 0]);
    });
}

#[test]
fn files_of_the_user_are_not_replaced() {
    let home = Home::new();
    let folder = &home.settings.folder;
    fs::create_dir_all(folder).unwrap();
    for name in ["歌手 - 歌.mp3", "歌手 - 歌 (1).mp3", "歌手 - 歌 (2).lrc"] {
        fs::write(folder.join(name), "mine").unwrap();
    }
    for id in [1, 2] {
        home.sell(id);
        home.service
            .change(|shop| shop.lyrics.insert(SongId(id), "[00:01]x".into()));
    }
    home.add_items(vec![Item::Song(song(1, "歌")), Item::Song(song(2, "歌"))]);
    let state = home.done(2);
    let mut names: Vec<_> = state
        .files()
        .iter()
        .map(|file| file.path.file_name().unwrap().to_str().unwrap())
        .collect();
    names.sort_unstable();
    assert_eq!(names, ["歌手 - 歌 (2).mp3", "歌手 - 歌 (3).mp3"]);
    for name in ["歌手 - 歌.mp3", "歌手 - 歌 (1).mp3", "歌手 - 歌 (2).lrc"] {
        assert_eq!(fs::read(folder.join(name)).unwrap(), b"mine");
    }
    assert!(folder.join("歌手 - 歌 (3).lrc").exists());
}

#[test]
fn only_a_few_are_loaded_at_once() {
    let mut home = Home::new();
    home.service.change(|shop| {
        for id in 1..=6 {
            shop.stop_at.insert(track(id), 10_000);
        }
    });
    (1..=6).for_each(|id| drop(home.sell(id)));
    let jobs = home.add(1..=6);
    let running = |state: &DownloadsState| -> Vec<usize> {
        let at = |job: &JobId| jobs.iter().position(|id| id == job).unwrap() + 1;
        let running = state
            .jobs
            .iter()
            .filter(|job| job.state == JobState::Running);
        let mut running: Vec<_> = running.map(|job| at(&job.id)).collect();
        running.sort_unstable();
        running
    };
    home.until("three", |state| running(state) == [1, 2, 3]);
    // The last one makes room.
    home.downloads().load_first(jobs[5]);
    let state = home.until("the chosen one", |state| running(state) == [1, 2, 6]);
    assert_eq!(state.jobs[0].id, jobs[5]);
    home.settings.at_once = 5;
    home.downloads().set_settings(home.settings.clone());
    home.until("five", |state| running(state) == [1, 2, 3, 4, 6]);
    home.settings.at_once = 1;
    home.downloads().set_settings(home.settings.clone());
    home.until("one", |state| running(state) == [6]);
    home.downloads().hold(true);
    home.until("none", |state| state.held && running(state).is_empty());
    home.service.change(|shop| shop.stop_at.clear());
    home.downloads().hold(false);
    home.done(6);
    // One after the other, in the order of the list.
    let order = home.downloads().state();
    let order: Vec<_> = order.files().iter().map(|file| file.item.track()).collect();
    assert_eq!(order, [6, 1, 2, 3, 4, 5].map(track));
}

#[test]
fn failures_are_told_apart() {
    let home = Home::new();
    let fail = |id, error: Error| {
        home.sell(id);
        home.service.change(|shop| {
            shop.refuse.insert(track(id), [error].into());
        });
        home.add([id])[0]
    };
    let refused = Error::new(ErrorKind::Refused, "x").with_notice("只能在线听");
    let failure = home.failed(fail(1, refused));
    assert_eq!(failure.kind, FailureKind::NotOffered);
    assert_eq!(failure.notice.as_deref(), Some("只能在线听"));
    assert!(!failure.kind.can_retry());
    let server = home.failed(fail(2, Error::new(ErrorKind::Server, "x")));
    assert_eq!(server.kind, FailureKind::Service);
    assert_eq!(home.downloads().state().stopped, None);

    // Nobody else can load anything either.
    let job = fail(3, Error::new(ErrorKind::Limit, "x"));
    assert_eq!(home.failed(job).kind, FailureKind::Limit);
    home.sell(4);
    let waiting = home.add([4])[0];
    let state = home.downloads().state();
    assert_eq!(state.stopped.as_ref().unwrap().kind, FailureKind::Limit);
    assert_eq!(state_of(&state, waiting), Some(JobState::Waiting));
    home.service
        .change(|shop| assert_eq!(shop.asked(track(4)), 0));
    // The one that says so was taken away: another one may say it.
    home.downloads().cancel(vec![job]);
    home.until("the next try", |state| {
        state.stopped.is_none() || state_of(state, waiting) != Some(JobState::Waiting)
    });
    home.downloads().restore_jobs(vec![job]);
    home.downloads().resume_all();
    home.until("the waiting one", |state| !state.files().is_empty());
    home.downloads().retry_all();
    home.until("the others", |state| {
        state.files().len() == 3 && state.jobs.len() == 1
    });

    let job = fail(5, Error::new(ErrorKind::SignedOut, "x"));
    let state = home.until("the stop", |state| state.stopped.is_some());
    assert_eq!(state_of(&state, job), Some(JobState::Waiting));
    home.downloads().hold(false);
    home.until("the file", |state| state.files().len() == 4);

    home.service.change(|shop| shop.trial = true);
    home.sell(6);
    assert_eq!(home.failed(home.add([6])[0]).kind, FailureKind::NotOffered);
}

#[test]
fn everything_waits_for_the_network() {
    let home = Home::new();
    home.sell(1);
    home.sell(2);
    home.service.change(|shop| shop.offline = true);
    let jobs = home.add([1, 2]);
    // Both had begun.
    let state = home.until("the stop", |state| {
        let mut jobs = jobs.iter().map(|job| state_of(state, *job));
        state.stopped.is_some() && jobs.all(|state| state == Some(JobState::Waiting))
    });
    assert_eq!(state.stopped.as_ref().unwrap().kind, FailureKind::Network);
    home.service.change(|shop| shop.offline = false);
    home.done(2);

    // But not for ever.
    home.service.change(|shop| shop.offline = true);
    home.sell(3);
    let job = home.add([3])[0];
    assert_eq!(home.failed(job).kind, FailureKind::Network);
}

#[test]
fn the_folder_has_to_be_right() {
    let mut home = Home::new();
    home.sell(1);
    let file = home.dir.path().join("file");
    fs::write(&file, "").unwrap();
    let check = |path: &Path| block_on(check_folder(path)).map_err(|failure| failure.kind);
    assert_eq!(check(Path::new(r"C:\")), Err(FailureKind::NoPermission));
    let unused = (b'D'..=b'Z')
        .rev()
        .map(|letter| format!(r"{}:\", char::from(letter)));
    if let Some(disk) = unused.into_iter().find(|disk| !Path::new(disk).exists()) {
        assert_eq!(
            check(&Path::new(&disk).join("music")),
            Err(FailureKind::NoFolder)
        );
    }
    let fresh = home.dir.path().join("a/b");
    assert_eq!(check(&fresh), Ok(()));
    assert_eq!(fs::read_dir(&fresh).unwrap().count(), 0);

    // Nothing is asked for before it is clear that there is a place for it.
    let good = home.settings.clone();
    home.settings.folder = file.join("music");
    home.downloads().set_settings(home.settings.clone());
    let job = home.add([1])[0];
    home.failed(job);
    home.service
        .change(|shop| assert_eq!(shop.asked(track(1)), 0));
    home.downloads().set_settings(good.clone());
    home.settings = good;
    home.downloads().retry_all();
    home.done(1);
}

#[test]
fn another_folder_takes_along_what_was_loaded() {
    let mut home = Home::new();
    home.sell(1);
    home.service.change(|shop| {
        shop.stop_at.insert(track(1), 100_000);
    });
    let job = home.add([1])[0];
    home.stopped_at(job, 100_000);
    home.downloads().pause_all();
    let old = std::mem::replace(&mut home.settings.folder, home.dir.path().join("other"));
    home.downloads().set_settings(home.settings.clone());
    home.service.change(|shop| shop.stop_at.clear());
    home.downloads().resume_all();
    let state = home.done(1);
    assert!(state.files()[0].path.starts_with(&home.settings.folder));
    assert!(!old.join(".lapis").exists());
    home.service
        .change(|shop| assert_eq!(shop.ranges(track(1))[1].start, 100_000));
}

#[test]
fn a_cancelled_download_leaves_nothing() {
    let home = Home::new();
    home.sell(1);
    home.service.change(|shop| {
        shop.stop_at.insert(track(1), 100_000);
    });
    let job = home.add([1])[0];
    home.stopped_at(job, 100_000);
    home.downloads().cancel(vec![job]);
    home.until("the end", |state| state.jobs.is_empty());
    let start = Instant::now();
    while !home.files().is_empty() {
        assert!(start.elapsed() < PATIENCE);
        thread::sleep(Duration::from_millis(2));
    }
    home.service.change(|shop| shop.stop_at.clear());
    home.downloads().restore_jobs(vec![job]);
    home.done(1);
    home.service
        .change(|shop| assert_eq!(shop.ranges(track(1))[1].start, 0));
}

#[test]
fn a_cancelled_download_goes_on_where_it_was() {
    let home = Home::new();
    home.sell(1);
    home.service.change(|shop| {
        shop.stop_at.insert(track(1), 100_000);
    });
    let job = home.add([1])[0];
    home.stopped_at(job, 100_000);
    home.downloads().cancel(vec![job]);
    // Else it may be all there before that.
    home.until("the end", |state| state.jobs.is_empty());
    home.service.change(|shop| shop.stop_at.clear());
    home.downloads().restore_jobs(vec![job]);
    home.done(1);
    home.service
        .change(|shop| assert_eq!(shop.ranges(track(1))[1].start, 100_000));
}

#[test]
fn what_was_asked_for_again_is_not_taken_back_as_well() {
    let home = Home::new();
    home.sell(1);
    home.service.change(|shop| {
        shop.stop_at.insert(track(1), 100_000);
    });
    let taken_back = |job: JobId| {
        home.downloads().restore_jobs(vec![job]);
        // After this it is known what came of it.
        home.add([]);
        home.downloads().state().jobs.len()
    };
    let first = home.add([1])[0];
    home.stopped_at(first, 100_000);
    home.downloads().cancel(vec![first]);
    home.until("the end", |state| state.jobs.is_empty());
    let second = home.add([1])[0];
    assert_eq!(taken_back(first), 1);
    home.stopped_at(second, 100_000);
    home.service.change(|shop| shop.stop_at.clear());
    home.downloads().pause_all();
    home.downloads().resume_all();
    home.done(1);
    assert_eq!(taken_back(first), 0);
}

#[test]
fn records_have_the_same_form_as_ever() {
    use super::hub::Wanted;
    use crate::queue::Row;
    let record = serde_json::json!({
        "item": Item::Song(song(1, "x")),
        "quality": Quality::ExHigh,
        "state": "Paused",
        "place": 3,
        "size": 100,
        "md5": null,
        "part": "part",
        "done": 50,
        "last_step": null,
        "replaces": 7,
    });
    let row: Row<Wanted> = serde_json::from_value(record.clone()).unwrap();
    assert_eq!(serde_json::to_value(&row).unwrap(), record);
}

#[test]
fn asking_for_what_stands_goes_on_with_it() {
    let home = Home::new();
    home.sell(1);
    home.service.change(|shop| {
        shop.stop_at.insert(track(1), 100_000);
    });
    let job = home.add([1])[0];
    home.stopped_at(job, 100_000);
    let twice = home.add_items(vec![Item::Song(song(1, "x"))]);
    assert_eq!((twice.jobs.len(), twice.coming), (0, 1));
    home.service.change(|shop| shop.stop_at.clear());
    home.downloads().pause(vec![job]);
    home.until("the pause", |state| {
        state_of(state, job) == Some(JobState::Paused)
    });
    let again = home.add_items(vec![Item::Song(song(1, "x"))]);
    assert_eq!((again.jobs, again.coming), (vec![job], 0));
    home.done(1);
}

#[test]
fn files_can_be_removed_and_loaded_again() {
    let mut home = Home::new();
    home.sell(1);
    home.service
        .change(|shop| shop.lyrics.insert(SongId(1), "[00:01]x".into()));
    home.add([1]);
    let file = home.done(1).files()[0].clone();

    // Another quality takes the place of the file.
    let jobs = block_on(
        home.downloads()
            .redo(vec![file.id], Some(Quality::Lossless)),
    )
    .unwrap();
    assert_eq!(jobs.len(), 1);
    let state = home.until("the new file", |state| {
        state.jobs.is_empty() && state.files().iter().all(|new| new.id != file.id)
    });
    assert_eq!(state.files().len(), 1);
    let file = state.files()[0].clone();
    assert_eq!(file.quality, Quality::Lossless);
    assert_eq!(home.files(), ["歌手 - 歌1.lrc", "歌手 - 歌1.mp3"]);

    let kept = block_on(home.downloads().remove(vec![file.id], true)).unwrap();
    assert!(kept.is_empty() && home.files().is_empty());
    assert!(home.downloads().state().files().is_empty());
    let failed = block_on(home.downloads().restore(vec![file.id])).unwrap();
    assert!(failed.is_empty());
    assert_eq!(home.files().len(), 2);
    assert_eq!(home.downloads().state().files().len(), 1);

    // Taken away by somebody else.
    fs::remove_file(&file.path).unwrap();
    home.open();
    home.until("the loss", |state| state.files()[0].missing);
    assert_eq!(home.add([1]).len(), 1);
    home.until("the new file", |state| {
        state.jobs.is_empty() && state.files().len() == 1 && !state.files()[0].missing
    });
}

#[test]
fn lyrics_of_the_user_stay_where_they_are() {
    let home = Home::new();
    (1..=2).for_each(|id| drop(home.sell(id)));
    home.service.change(|shop| {
        for id in 1..=2 {
            shop.lyrics.insert(SongId(id), "[00:01]x".into());
        }
    });
    fs::create_dir_all(&home.settings.folder).unwrap();
    let mine = home.settings.folder.join("歌手 - 歌1.lrc");
    fs::write(&mine, "mine").unwrap();
    home.add([1, 2]);
    let state = home.done(2);
    assert_eq!(state.file_of(track(2)).unwrap().item.track(), track(2));
    assert!(state.file_of(track(3)).is_none());
    let ids: Vec<_> = state.files().iter().map(|file| file.id).collect();
    block_on(home.downloads().remove(ids.clone(), true)).unwrap();
    assert_eq!(home.files(), ["歌手 - 歌1.lrc"]);
    assert_eq!(fs::read(&mine).unwrap(), b"mine");

    // One that went another way does not keep the others in the bin.
    let lost = state.file_of(track(1)).unwrap();
    paths::unrecycle(vec![((), lost.path.to_path_buf())]);
    fs::remove_file(&lost.path).unwrap();
    let failed = block_on(home.downloads().restore(ids)).unwrap();
    assert_eq!((failed.len(), failed[0].0), (1, lost.id));
    home.until("the loss", |state| {
        state.file_of(track(1)).is_none() && state.file_of(track(2)).is_some()
    });
    let mut files = home.files();
    files.retain(|name| name.contains('2'));
    assert_eq!(files, ["歌手 - 歌2.lrc", "歌手 - 歌2.mp3"]);
}

#[test]
fn nonsense_from_the_service_is_no_full_disk() {
    let home = Home::new();
    home.sell(1);
    home.service
        .change(|shop| shop.sizes.insert(track(1), u64::MAX));
    let job = home.add([1])[0];
    assert_eq!(home.failed(job).kind, FailureKind::Service);
    assert!(home.downloads().state().stopped.is_none());
}

#[test]
fn a_new_database_gets_everything_again() {
    let mut home = Home::new();
    home.sell(1);
    home.sell(2);
    home.add([1]);
    let file = home.done(1).files()[0].id;
    home.service
        .change(|shop| shop.stop_at.insert(track(2), 10_000));
    let job = home.add([2])[0];
    home.stopped_at(job, 10_000);
    let database = home.downloads().worker.ask(|hub| hub.database().clone());
    testing::damage(&block_on(database).unwrap());
    home.until("the news", |state| {
        matches!(state.opened, Opened::Replaced(_))
    });
    home.open();
    let state = home.downloads().state();
    assert_eq!((state.jobs[0].id, state.files()[0].id), (job, file));
}

#[test]
fn being_stopped_in_the_last_moment_makes_no_second_file() {
    let mut home = Home::new();
    home.sell(1);
    home.add([1]);
    let file = (*home.done(1).files()[0]).clone();
    home.downloads = None;
    // As if the power had failed right after the file got its name.
    let row = serde_json::json!({
        "item": Item::Song(song(1, "歌1")),
        "quality": Quality::ExHigh,
        "state": "Running",
        "place": 0,
        "size": 5,
        "done": 5,
        "last_step": file,
    });
    let database = home.database();
    block_on(database.run(move |file| {
        file.execute("DELETE FROM download_files", [])?;
        let row = (7, row.to_string());
        file.execute("INSERT INTO download_jobs VALUES (?, ?)", row)
    }))
    .unwrap();
    drop(database);
    for _ in 0..2 {
        home.open();
        let state = home.downloads().state();
        assert!(state.jobs.is_empty());
        assert_eq!(*state.files()[0], file);
    }
}

#[test]
fn a_file_that_could_not_be_written_down_is_not_lost() {
    let mut home = Home::new();
    home.sell(1);
    let run = |home: &Home, sql: &'static str| {
        let database = home.downloads().worker.ask(|hub| hub.database().clone());
        let database = block_on(database).unwrap();
        block_on(database.run(move |file| file.execute_batch(sql))).unwrap();
    };
    run(
        &home,
        "CREATE TRIGGER refuse BEFORE INSERT ON download_files
         BEGIN SELECT RAISE(ABORT, 'as the test wants it'); END",
    );
    home.add([1]);
    home.done(1);
    run(&home, "DROP TRIGGER refuse");
    home.open();
    let state = home.downloads().state();
    assert_eq!((state.jobs.len(), state.files().len()), (0, 1));
    assert_eq!(home.files().len(), 1);
}

#[test]
fn episodes_and_cloud_files_are_downloaded_too() {
    let home = Home::new();
    let host = UserRef {
        id: UserId(7),
        name: "主播".into(),
        avatar: lapis_model::Artwork::None,
    };
    let episode = Episode {
        id: EpisodeId(5),
        title: "节目".into(),
        artwork: lapis_model::Artwork::None,
        podcast: PodcastRef {
            id: PodcastId(6),
            title: "播客".into(),
            artwork: lapis_model::Artwork::None,
        },
        host: Some(host),
        play_count: 9,
        mark: None,
        number: Some(3),
        published_at: None,
        duration: Duration::from_secs(60),
        description: None,
        songs: Vec::new(),
    };
    let cloud = |id, matched, name: &str| CloudFile {
        song: song(id, "云"),
        matched,
        name: name.into(),
        size: 0,
        bitrate: 256_000,
        added_at: None,
    };
    home.service.change(|shop| {
        let file: Arc<[u8]> = testing::mp3(61).into();
        shop.files
            .insert(Track::Episode(EpisodeId(5)), file.clone());
        shop.files.insert(track(1), file.clone());
        shop.files.insert(track(2), file);
        let label = Label {
            aliases: ["别名".into()].into(),
            artwork: 77,
            ..Label::default()
        };
        shop.labels.insert(track(1), label);
    });
    home.add_items(vec![
        Item::Episode(episode),
        Item::Cloud(cloud(1, true, "a.MP3")),
        // Not everything after a point is an extension.
        Item::Cloud(cloud(2, false, "01. A Title?")),
    ]);
    let state = home.done(3);
    let unnamed = home.files().iter().any(|name| name.ends_with("云 (1).mp3"));
    assert!(unnamed || home.files().iter().any(|name| name.ends_with("云.mp3")));
    let find = |track| {
        state
            .files()
            .iter()
            .find(|file| file.item.track() == track)
            .unwrap()
    };
    let file = find(Track::Episode(EpisodeId(5)));
    assert!(file.path.ends_with(r"电台节目\主播 - 节目.mp3"));
    let info = tags::read(&file.path).unwrap();
    assert_eq!((&*info.tags.title, &*info.tags.album), ("节目", "播客"));
    let note = Note::parse(&info.note.unwrap()).unwrap();
    assert_eq!(note.kind, NoteKind::Episode);

    // The user's own file only gets the note, or nothing at all.
    let info = tags::read(&find(track(1)).path).unwrap();
    let note = info.note.unwrap();
    let json = Note::parse(&note).unwrap().json;
    assert!(json.contains("别名") && json.contains("77"), "{json}");
    assert_eq!(find(track(1)).path.extension().unwrap(), "MP3");
    let old = fs::read(&find(track(2)).path).unwrap();
    assert_eq!(old, testing::mp3(61));
}

/// Made-up songs, in every form that they are kept in, for other programs to
/// look at.
/// `LAPIS_SAMPLES_TO=<directory> cargo test -p lapis-files -- --ignored write_samples`
#[test]
#[ignore = "writes files for other programs"]
fn write_samples() {
    let to = std::env::var_os("LAPIS_SAMPLES_TO").expect("LAPIS_SAMPLES_TO is not set");
    let vectors: serde_json::Value =
        serde_json::from_str(include_str!("../../testdata/tags.json")).unwrap();
    let cover = vectors["cover"].as_str().unwrap();
    let cover = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, cover);
    let mut home = Home::new();
    home.cover = cover.unwrap().into();
    home.settings.folder = to.into();
    home.open();
    let files = [
        (1, testing::mp3(61), false),
        (2, testing::flac(61), false),
        (3, testing::m4a(61), false),
        (4, testing::flac(61), true),
        (5, testing::mp3(61), true),
    ];
    home.service.change(|shop| {
        for (id, file, sealed) in files {
            shop.files.insert(track(id), file.into());
            shop.lyrics
                .insert(SongId(id), "{\"t\":0,\"c\":[]}\n[00:01.00]一\n".into());
            let label = Label {
                sealed,
                disc: "01".into(),
                aliases: ["别名".into()].into(),
                translations: ["Translated".into()].into(),
                artwork: 40,
                video: 50,
                fee: i32::from(sealed),
                flag: 4,
            };
            shop.labels.insert(track(id), label);
        }
    });
    home.add(1..=5);
    for file in home.done(5).files().iter() {
        println!("{}", file.path.display());
    }
}

impl Home {
    fn use_folder(&mut self, name: &str) {
        self.settings.folder = self.dir.path().join(name);
        self.downloads().set_settings(self.settings.clone());
    }

    /// Moves everything into the folder of the settings, to the end.
    #[track_caller]
    fn move_all(&self) -> Moving {
        // What was asked for before has begun once this is answered.
        self.add_items(Vec::new());
        let elsewhere = self.downloads().state().elsewhere();
        self.downloads().move_files(elsewhere);
        self.add_items(Vec::new());
        self.moved()
    }

    #[track_caller]
    fn moved(&self) -> Moving {
        let state = self.until("the end of the move", |state| {
            let moving = state.moving.as_ref();
            moving.is_some_and(|moving| moving.state == MoveState::Done && moving.left == 0)
        });
        state.moving.clone().unwrap()
    }

    /// Every file is where the state says, and is what it was.
    #[track_caller]
    fn all_here(&self) {
        for file in self.downloads().state().files().iter() {
            let info = tags::read(&file.path).unwrap();
            let Item::Song(song) = &*file.item else {
                unreachable!("only songs here")
            };
            assert_eq!(info.tags.title, song.title);
            assert_eq!(fs::metadata(&file.path).unwrap().len(), file.size);
        }
    }
}

#[test]
fn files_go_along_into_another_folder() {
    // Within a disk, and to another one.
    for new in ["new", paths::OTHER_DISK] {
        let mut home = Home::new();
        home.settings.subfolders = Subfolders::ArtistAlbum;
        home.downloads().set_settings(home.settings.clone());
        (1..=3).for_each(|id| drop(home.sell(id)));
        home.service.change(|shop| {
            shop.lyrics.insert(SongId(1), "[00:01]x".into());
            let sealed = Label {
                sealed: true,
                ..Label::default()
            };
            shop.labels.insert(track(2), sealed);
        });
        home.add([1, 2, 3]);
        home.done(3);
        let before = home.files();
        let old = home.settings.folder.clone();
        let mine = old.join(r"群星\专辑\歌手 - 歌3.lrc");
        fs::write(&mine, "mine").unwrap();

        // Until then they play from the old one.
        home.use_folder(new);
        home.until("the folder", |state| state.elsewhere().len() == 3);
        home.all_here();
        // A name that is taken, and a song that is playing.
        let taken = home.settings.folder.join(r"群星\专辑\歌手 - 歌1.lrc");
        fs::create_dir_all(taken.parent().unwrap()).unwrap();
        fs::write(&taken, "mine").unwrap();
        let state = home.downloads().state();
        let playing = crate::AudioFile::open(&state.file_of(track(3)).unwrap().path).unwrap();
        let mut sound = vec![0; playing.size() as usize];
        assert_eq!(playing.read_at(0, &mut sound[..1000]).unwrap(), 1000);

        let moving = home.move_all();
        assert_eq!((moving.moved, moving.failed.len()), (3, 0), "{new}");
        assert_eq!(playing.read_at(0, &mut sound).unwrap(), sound.len());
        home.all_here();
        let mut expected: Vec<_> = before
            .iter()
            .map(|name| name.replace("歌1.", "歌1 (1)."))
            .collect();
        expected.push(r"群星\专辑\歌手 - 歌1.lrc".into());
        expected.sort();
        let files = home.files();
        assert_eq!(files, expected);
        assert_eq!(fs::read(&taken).unwrap(), b"mine");
        // What belongs to somebody else is still there, and no empty directory.
        assert_eq!(fs::read(&mine).unwrap(), b"mine");
        assert!(!old.join("VipSongsDownload").exists());
        let progress = home.downloads().move_progress();
        assert!(progress.size > 0 && progress.done == progress.size);

        drop(playing);
        home.open();
        let state = home.downloads().state();
        assert!(state.moving.is_none() && state.elsewhere().is_empty());
        home.all_here();

        // And back.
        home.settings.folder = old;
        home.downloads().set_settings(home.settings.clone());
        assert_eq!(home.move_all().moved, 3);
        home.all_here();
        home.downloads().cancel_move();
        home.until("nothing to show", |state| state.moving.is_none());
    }
}

#[test]
fn a_file_that_cannot_go_stays() {
    use std::os::windows::fs::OpenOptionsExt;
    const READ: u32 = 1;

    for new in ["new", paths::OTHER_DISK] {
        let mut home = Home::new();
        (1..=2).for_each(|id| drop(home.sell(id)));
        home.add([1, 2]);
        let state = home.done(2);
        let file = state.file_of(track(1)).unwrap().clone();
        // Others may read it, but not move it away.
        let open = fs::File::options()
            .read(true)
            .share_mode(READ)
            .open(&file.path)
            .unwrap();
        home.use_folder(new);
        let moving = home.move_all();
        assert_eq!((moving.moved, moving.failed.len()), (1, 1), "{new}");
        assert_eq!(moving.failed[0].0, file.id);
        assert_eq!(moving.failed[0].1.kind, FailureKind::InUse);
        let state = home.downloads().state();
        assert_eq!(state.file_of(track(1)).unwrap().path, file.path);
        assert_eq!(home.files(), ["歌手 - 歌2.mp3"]);
        home.all_here();

        drop(open);
        let moving = home.move_all();
        assert!(moving.failed.is_empty());
        assert_eq!(home.files().len(), 2);
        home.all_here();
    }
}

#[test]
fn a_move_goes_on_after_a_restart() {
    let mut home = Home::new();
    (1..=4).for_each(|id| drop(home.sell(id)));
    home.add([1, 2, 3, 4]);
    let files = home.done(4).files().clone();
    let old = home.settings.folder.clone();
    let new = home.dir.path().join("new");
    fs::create_dir_all(new.join(".lapis")).unwrap();
    home.downloads = None;
    // As if the power had failed: one is there, one is in both places, one has
    // not left, and one was only going to have its turn.
    let to = |at: usize| new.join(files[at].path.file_name().unwrap());
    fs::rename(&files[0].path, to(0)).unwrap();
    fs::copy(&files[1].path, to(1)).unwrap();
    let half = new.join(format!(".lapis/{}.move", files[2].id.0));
    fs::write(&half, "half").unwrap();
    let rows: Vec<_> = files
        .iter()
        .enumerate()
        .map(|(at, file)| {
            let mut row = serde_json::to_value(&**file).unwrap();
            row["moving"] = match at {
                3 => "Waiting".into(),
                _ => serde_json::json!({ "To": to(at) }),
            };
            (file.id.0 as i64, row.to_string())
        })
        .collect();
    let database = home.database();
    block_on(database.run(move |file| {
        for (id, record) in rows {
            let change = "UPDATE download_files SET record = ? WHERE id = ?";
            file.execute(change, (record, id))?;
        }
        Ok(())
    }))
    .unwrap();
    drop(database);

    home.settings.folder = new;
    home.open();
    let state = home.downloads().state();
    let moving = state.moving.as_ref().unwrap();
    assert_eq!((&moving.state, moving.left), (&MoveState::Paused, 2));
    assert_eq!(state.elsewhere().len(), 2);
    assert!(!half.exists() && !files[1].path.exists());
    home.all_here();
    home.downloads().resume_move();
    assert_eq!(home.moved().moved, 2);
    assert_eq!(home.files().len(), 4);
    assert_eq!(fs::read_dir(old).unwrap().count(), 0);
    home.all_here();
}

#[test]
fn a_move_can_be_interrupted_at_any_time() {
    for wait in [0, 1, 3, 10, 30] {
        let mut home = Home::new();
        (1..=5).for_each(|id| drop(home.sell(id)));
        home.add(1..=5);
        let old = home.done(5).files().clone();
        home.use_folder(paths::OTHER_DISK);
        home.until("the folder", |state| state.elsewhere().len() == 5);
        let ids: Vec<_> = old.iter().map(|file| file.id).collect();
        home.downloads().move_files(ids.clone());
        thread::sleep(Duration::from_millis(wait));
        // One of them is wanted for something else.
        let kept = block_on(home.downloads().remove(vec![ids[4]], true)).unwrap();
        assert!(kept.is_empty());
        home.downloads().pause_move();
        home.until("the pause", |state| {
            state.moving.as_ref().unwrap().state != MoveState::Running
        });
        home.all_here();
        // In one place only.
        let count = |home: &Home| {
            let there = old.iter().filter(|file| file.path.exists());
            home.files().len() + there.count()
        };
        assert_eq!(count(&home), 4);
        home.downloads().resume_move();
        thread::sleep(Duration::from_millis(wait));
        home.downloads().cancel_move();
        let state = home.until("the end", |state| state.moving.is_none());
        assert_eq!(state.files().len(), 4);
        home.all_here();
        assert_eq!(count(&home), 4);

        let failed = block_on(home.downloads().restore(vec![ids[4]])).unwrap();
        assert!(failed.is_empty());
        home.move_all();
        assert_eq!(home.files().len(), 5);
        home.all_here();
    }
}

#[test]
fn what_is_on_its_way_ends_up_in_the_new_folder() {
    let mut home = Home::new();
    (1..=2).for_each(|id| drop(home.sell(id)));
    home.add([1]);
    home.done(1);
    home.service
        .change(|shop| shop.stop_at.insert(track(2), 300_000));
    let job = home.add([2])[0];
    home.stopped_at(job, 300_000);
    let old = home.settings.folder.clone();
    home.use_folder("new");
    assert_eq!(home.move_all().moved, 1);
    home.service.change(|shop| shop.stop_at.clear());
    home.done(2);
    assert_eq!(home.files(), ["歌手 - 歌1.mp3", "歌手 - 歌2.mp3"]);
    // It went on where it was, from the same address.
    home.service.change(|shop| {
        assert_eq!(shop.asked(track(2)), 1);
        assert_eq!(shop.ranges(track(2))[1].start, 300_000);
    });
    assert_eq!(fs::read_dir(old).unwrap().count(), 0);
    assert!(home.downloads().state().elsewhere().is_empty());
}

// Files that somebody else put into the folder.

impl Home {
    /// A file as the service's client leaves it.
    fn put_noted(&self, name: &str, id: u64, sound: &[u8]) -> PathBuf {
        let json = format!(
            r#"{{"musicId":{id},"musicName":"歌{id}","artist":[["歌手",20]],"album":"专辑"}}"#
        );
        let kind = NoteKind::Song;
        self.put(name, sound, &Note { kind, json }.text())
    }

    fn put(&self, name: &str, sound: &[u8], comment: &str) -> PathBuf {
        let bare = self.dir.path().join("bare");
        fs::write(&bare, sound).unwrap();
        let path = self.settings.folder.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        // It is not there before all of it is.
        let ready = self.dir.path().join("ready");
        let tags = NewTags {
            title: "标签",
            note: Some(comment),
            ..NewTags::default()
        };
        label(&bare, &ready, &tags).unwrap();
        fs::rename(ready, &path).unwrap();
        path
    }

    #[track_caller]
    fn listed(&self, names: &[&str]) -> Arc<DownloadsState> {
        let name = |path: &Path| {
            let below = path.strip_prefix(&self.settings.folder);
            let below = below.unwrap_or(path);
            below.to_string_lossy().replace('\\', "/")
        };
        self.until("these files", |state| {
            let mut listed: Vec<_> = state.files().iter().map(|file| name(&file.path)).collect();
            listed.sort();
            listed == names
        })
    }

    #[track_caller]
    fn others(&self, names: &[&str]) {
        self.until("the others", |state| {
            state.others.as_ref().is_some_and(|others| {
                let others = others.iter().map(|path| path.file_name().unwrap());
                others.eq(names.iter().map(|name| std::ffi::OsStr::new(*name)))
            })
        });
    }

    fn upgrade(&self, id: u64, from: Quality, to: Quality) -> Vec<JobId> {
        let item = Item::Song(song(id, &format!("歌{id}")));
        block_on(self.downloads().upgrade(vec![Upgrade { item, from }], to)).unwrap()
    }
}

#[test]
fn files_of_the_services_client_are_downloads() {
    let mut home = Home::new();
    home.put_noted("a.mp3", 1, &testing::mp3(60));
    home.put_noted("VipSongsDownload/b.flac", 2, &testing::flac(60));
    home.put(
        "cut.mp3",
        &testing::mp3(60),
        "163 key(Don't modify):L64FU3W4YxX3ZFTmbZ",
    );
    home.put("mine.mp3", &testing::mp3(60), "");
    fs::write(home.settings.folder.join("mine.ogg"), "?").unwrap();
    fs::write(home.settings.folder.join("video.mp4"), "?").unwrap();
    home.open();
    let state = home.listed(&["VipSongsDownload/b.flac", "a.mp3"]);
    home.others(&["cut.mp3", "mine.mp3", "mine.ogg"]);
    let file = state.file_of(track(1)).unwrap();
    assert_eq!(
        (&**file.item.title(), file.quality),
        ("歌1", Quality::Standard)
    );
    assert!(file.is_found());
    let flac = state.file_of(track(2)).unwrap();
    assert_eq!(flac.quality, Quality::Lossless);
    // It is here already.
    let again = home.add_items(vec![Item::Song(song(1, "x"))]);
    assert_eq!((again.jobs.len(), again.already), (0, 1));

    // The same ones at the next start, without a second look into them.
    let (path, id) = (file.path.clone(), file.id);
    let before = fs::metadata(&path).unwrap();
    let nonsense = vec![1; before.len() as usize];
    fs::write(&path, nonsense).unwrap();
    let written = fs::File::options().write(true).open(&path).unwrap();
    written.set_modified(before.modified().unwrap()).unwrap();
    drop(written);
    home.open();
    home.others(&["cut.mp3", "mine.mp3", "mine.ogg"]);
    let state = home.listed(&["VipSongsDownload/b.flac", "a.mp3"]);
    assert_eq!(state.file_of(track(1)).unwrap().id, id);

    // Those that others take away or change are followed.
    fs::remove_file(&path).unwrap();
    home.listed(&["VipSongsDownload/b.flac"]);
    home.put_noted("mine.mp3", 3, &testing::mp3(61));
    home.listed(&["VipSongsDownload/b.flac", "mine.mp3"]);
    home.others(&["cut.mp3", "mine.ogg"]);
}

#[test]
fn the_best_file_of_a_song_is_the_one() {
    let home = Home::new();
    home.sell(1);
    home.add([1]);
    let own = home.done(1).files()[0].clone();
    // ExHigh by what the service called it.
    home.put_noted("low.mp3", 1, &testing::mp3(60));
    home.others(&["low.mp3"]);
    assert_eq!(home.downloads().state().files()[0].id, own.id);
    let better = home.put_noted("better.flac", 1, &testing::flac(60));
    home.listed(&["better.flac"]);
    // Then the next best. By the sound itself the other two are the same.
    fs::remove_file(better).unwrap();
    home.listed(&["low.mp3"]);
    home.others(&["歌手 - 歌1.mp3"]);
}

#[test]
fn what_was_taken_off_the_list_does_not_come_up_again() {
    let mut home = Home::new();
    home.sell(2);
    home.add([2]);
    home.done(1);
    let path = home.put_noted("a.mp3", 1, &testing::mp3(60));
    let state = home.listed(&["a.mp3", "歌手 - 歌2.mp3"]);
    let ids: Vec<_> = state.files().iter().map(|file| file.id).collect();
    block_on(home.downloads().remove(ids.clone(), false)).unwrap();
    home.listed(&[]);
    // Nor under another name.
    fs::rename(&path, path.with_file_name("b.mp3")).unwrap();
    home.put_noted("c.mp3", 3, &testing::mp3(60));
    home.listed(&["c.mp3"]);
    home.open();
    home.put_noted("d.mp3", 4, &testing::mp3(60));
    home.listed(&["c.mp3", "d.mp3"]);
    home.others(&[]);

    // Until the user wants it again.
    let again = home.add_items(vec![Item::Song(song(1, "x"))]);
    assert_eq!((again.jobs.len(), again.already), (0, 1));
    home.listed(&["b.mp3", "c.mp3", "d.mp3"]);
}

#[test]
fn a_found_file_can_be_deleted_and_put_back() {
    let home = Home::new();
    home.put_noted("a.mp3", 1, &testing::mp3(60));
    let id = home.listed(&["a.mp3"]).files()[0].id;
    let kept = block_on(home.downloads().remove(vec![id], true)).unwrap();
    assert!(kept.is_empty() && home.files().is_empty());
    let failed = block_on(home.downloads().restore(vec![id])).unwrap();
    assert!(failed.is_empty());
    let state = home.listed(&["a.mp3"]);
    assert_eq!(state.files()[0].id, id);
}

#[test]
fn an_upgrade_takes_the_place_of_the_old_file() {
    let home = Home::new();
    home.sell(1);
    let path = home.put_noted("official.mp3", 1, &testing::mp3(60));
    fs::write(path.with_extension("lrc"), "[00:01]x").unwrap();
    home.listed(&["official.mp3"]);
    // It plays at the moment.
    let playing = crate::AudioFile::open(&path).unwrap();
    assert_eq!(
        home.upgrade(1, Quality::Standard, Quality::Lossless).len(),
        1
    );
    let state = home.listed(&["歌手 - 歌1.mp3"]);
    assert!(state.jobs.is_empty());
    assert_eq!(state.files()[0].quality, Quality::Lossless);
    home.until("the end of the old file", |_| !path.exists());
    assert_eq!(home.files(), ["歌手 - 歌1.mp3"]);
    drop(playing);
    // There is nothing to do any more.
    assert!(
        home.upgrade(1, Quality::Standard, Quality::Lossless)
            .is_empty()
    );
}

#[test]
fn a_file_in_another_place_stays_when_there_is_a_better_one() {
    let mut home = Home::new();
    home.sell(1);
    let old = home.put_noted("a.mp3", 1, &testing::mp3(60));
    home.listed(&["a.mp3"]);
    home.settings.folder = home.dir.path().join("other");
    home.downloads().set_settings(home.settings.clone());
    home.until("the other folder", |state| {
        state.folder == home.settings.folder
    });
    home.upgrade(1, Quality::Standard, Quality::Lossless);
    let state = home.listed(&["歌手 - 歌1.mp3"]);
    assert_eq!(state.file_of(track(1)).unwrap().quality, Quality::Lossless);
    assert!(old.exists());
}

#[test]
fn an_upgrade_that_is_none_changes_nothing() {
    let home = Home::new();
    home.sell(1);
    home.service
        .change(|shop| shop.most = Some(Quality::Standard));
    home.put_noted("a.mp3", 1, &testing::mp3(60));
    home.listed(&["a.mp3"]);
    let job = home.upgrade(1, Quality::Standard, Quality::Lossless)[0];
    assert_eq!(home.failed(job).kind, FailureKind::NotBetter);
    // Nobody is told if they did not ask.
    home.downloads().cancel(vec![job]);
    home.quietly(1, None);
    let asked = |count| move |shop: &mut testing::Shop| shop.asked(track(1)) == count;
    home.until("the question", |_| home.service.change(asked(2)));
    home.until("the end", |state| state.jobs.is_empty());
    // And it is not tried again and again.
    home.quietly(1, None);
    block_on(home.downloads().add(Vec::new(), Quality::Standard)).unwrap();
    assert!(home.service.change(asked(2)));
    home.until("nothing left of it", |_| home.files() == ["a.mp3"]);
}

impl Home {
    fn quietly(&self, id: u64, loaded: Option<Loaded>) {
        let song = Upgrade {
            item: Item::Song(song(id, &format!("歌{id}"))),
            from: Quality::Standard,
        };
        self.downloads()
            .upgrade_quietly(song, Quality::Lossless, loaded);
    }
}

#[test]
fn nobody_sees_a_quiet_upgrade() {
    let home = Home::new();
    let sound = home.sell(1);
    home.put_noted("a.mp3", 1, &testing::mp3(60));
    home.listed(&["a.mp3"]);
    let bytes = sound.clone();
    let loaded = Loaded {
        size: sound.len() as u64,
        md5: md5(&sound).into(),
        read: Box::new(move |at, buffer| {
            let rest = &bytes[at as usize..];
            let count = rest.len().min(buffer.len());
            buffer[..count].copy_from_slice(&rest[..count]);
            Ok(count)
        }),
    };
    let (saw, mut watch) = (Arc::new(Mutex::new(0)), home.downloads().watch());
    let shown = home.downloads().shown.clone();
    let count = saw.clone();
    let look = thread::spawn(move || {
        while block_on(watch.changed()) {
            *count.lock().unwrap() += shown.get().jobs.len();
        }
    });
    home.quietly(1, Some(loaded));
    let state = home.listed(&["歌手 - 歌1.mp3"]);
    assert_eq!(state.files()[0].quality, Quality::Lossless);
    // What was there was not loaded again.
    assert!(home.service.change(|shop| shop.ranges(track(1)).is_empty()));
    let bytes = fs::read(&state.files()[0].path).unwrap();
    assert!(bytes.windows(sound.len()).any(|window| window == sound));
    drop(home);
    look.join().unwrap();
    assert_eq!(*saw.lock().unwrap(), 0);
}

/// `LAPIS_FOLDER=… cargo test -p lapis-files --release -- --ignored --nocapture a_real_folder`
#[test]
#[ignore = "only tells what is in a folder of this machine"]
fn a_real_folder() {
    let folder = PathBuf::from(std::env::var_os("LAPIS_FOLDER").unwrap());
    super::found::tell(&folder);
}
