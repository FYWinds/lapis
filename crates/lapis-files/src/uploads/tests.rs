use std::{
    fs, thread,
    time::{Duration, Instant},
};

use futures_lite::future::block_on;

use super::*;
use crate::{
    label::{NewTags, label},
    testing::{self, PATIENCE, Service, cloud_file},
    worker::Hub as _,
};

const QUICK: Pace = Pace {
    retry: Duration::from_millis(1),
    outage: Duration::from_millis(100),
    regret: Duration::from_millis(100),
    settle: Duration::from_millis(50),
};

struct Home {
    dir: tempfile::TempDir,
    service: Service,
    account: UserId,
    uploads: Option<Uploads>,
}

impl Home {
    fn new() -> Self {
        let mut home = Self {
            dir: tempfile::tempdir().unwrap(),
            service: Service::new(),
            account: UserId(1),
            uploads: None,
        };
        home.open();
        home
    }

    /// Again, if it is open.
    fn open(&mut self) {
        self.uploads = None;
        let config = UploadsConfig {
            database: Database::open(self.dir.path().join("test.db"), [SCHEMA]),
            cloud: Arc::new(self.service.clone()),
            account: self.account,
            at_once: 2,
        };
        self.uploads = Some(Uploads::build(config, QUICK));
        self.until("the records", |state| state.loaded);
    }

    fn uploads(&self) -> &Uploads {
        self.uploads.as_ref().unwrap()
    }

    fn put(&self, name: &str, size: usize) -> PathBuf {
        let path = self.dir.path().join("music").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, vec![1; size]).unwrap();
        path
    }

    fn add(&self, paths: &[&Path]) -> UploadsAdded {
        let paths = paths.iter().map(|path| path.to_path_buf()).collect();
        block_on(self.uploads().add(paths)).unwrap()
    }

    fn stop_at(&self, name: &str, place: u64) {
        self.service
            .change(|shop| shop.stop_uploads.insert(name.into(), place));
    }

    fn go_on(&self) {
        self.service.change(|shop| shop.stop_uploads.clear());
    }

    /// Which files the service was asked to take.
    fn sent(&self) -> Vec<String> {
        let name = |upload: &lapis_model::Upload| {
            let name = upload.path.file_name().unwrap();
            name.to_string_lossy().into_owned()
        };
        self.service
            .change(|shop| shop.uploads.iter().map(name).collect())
    }

    #[track_caller]
    fn until(&self, what: &str, is: impl Fn(&UploadsState) -> bool) -> Arc<UploadsState> {
        let start = Instant::now();
        loop {
            let state = self.uploads().state();
            if is(&state) {
                return state;
            }
            assert!(start.elapsed() < PATIENCE, "never came: {what}: {state:?}");
            thread::sleep(Duration::from_millis(2));
        }
    }

    #[track_caller]
    fn done(&self, count: usize) -> Arc<UploadsState> {
        self.until("the files", |state| {
            state.finished.len() == count && state.jobs.is_empty()
        })
    }

    #[track_caller]
    fn stopped(&self, kind: UploadFailureKind) -> Arc<UploadsState> {
        self.until("the stop", |state| {
            state.stopped.as_ref().is_some_and(|f| f.kind == kind)
        })
    }

    #[track_caller]
    fn sent_up_to(&self, job: UploadId, place: u64) {
        let start = Instant::now();
        while self.uploads().progress().get(&job).map(|p| p.done) != Some(place) {
            assert!(start.elapsed() < PATIENCE, "never came to {place}");
            thread::sleep(Duration::from_millis(2));
        }
    }
}

fn states(state: &UploadsState) -> Vec<UploadState> {
    state.jobs.iter().map(|job| job.state.clone()).collect()
}

fn failure(state: &UploadsState, at: usize) -> UploadFailureKind {
    match &state.jobs[at].state {
        UploadState::Failed(failure) => failure.kind,
        state => panic!("{state:?}"),
    }
}

#[test]
fn a_folder_is_sent_without_what_is_there_already() {
    let home = Home::new();
    let first = home.put("deeper/a.mp3", 0);
    let bare = home.dir.path().join("bare");
    fs::write(&bare, testing::mp3(61)).unwrap();
    let tags = NewTags {
        title: "一",
        artist: "甲/乙",
        album: "专辑",
        ..NewTags::default()
    };
    label(&bare, &first, &tags).unwrap();
    home.put("b.FLAC", 20);
    home.put("c.wav", 30);
    home.put("notes.txt", 5);
    home.put("d.ogg", 40);
    // Two pages of others before it, and one that only has the name.
    home.service.change(|shop| {
        for (id, name) in ["1.mp3", "2.mp3", "3.mp3"].iter().enumerate() {
            shop.drive.push(cloud_file(id as u64, name, 1));
        }
        shop.drive.push(cloud_file(9, "C.wav", 30));
        shop.drive.push(cloud_file(10, "d.ogg", 41));
    });
    let added = home.add(&[&home.dir.path().join("music")]);
    assert_eq!(added.jobs.len(), 4);
    let state = home.done(4);
    let already = state.finished.iter().filter(|file| file.already);
    let already: Vec<_> = already.map(|file| file.file.song.id.0).collect();
    assert_eq!(already, [9]);
    let mut sent = home.sent();
    sent.sort();
    assert_eq!(sent, ["a.mp3", "b.FLAC", "d.ogg"]);

    home.service.change(|shop| {
        let mut uploads = shop.uploads.iter();
        let upload = uploads.find(|upload| upload.path == first).unwrap();
        assert_eq!((&*upload.tags.title, &*upload.tags.album), ("一", "专辑"));
        assert_eq!(upload.tags.duration.as_secs_f32().round(), 61.0);
        assert_eq!(upload.bitrate, 128_000);
    });

    // Once more: now all of it is there.
    home.add(&[&home.dir.path().join("music")]);
    let state = home.done(8);
    assert!(state.finished[4..].iter().all(|file| file.already));
    assert_eq!(home.sent().len(), 3);
}

#[test]
fn only_so_many_are_sent_at_once() {
    let home = Home::new();
    let files: Vec<_> = (0..4)
        .map(|n| home.put(&format!("{n}.mp3"), 100 + n))
        .collect();
    (0..4).for_each(|n| home.stop_at(&format!("{n}.mp3"), 50));
    let paths: Vec<&Path> = files.iter().map(PathBuf::as_path).collect();
    let jobs = home.add(&paths).jobs;
    home.sent_up_to(jobs[0], 50);
    home.sent_up_to(jobs[1], 50);
    use TransferState::{Paused, Processing, Running, Waiting};
    let state = home.uploads().state();
    assert_eq!(states(&state), [Running, Running, Waiting, Waiting]);
    // The service's work does not hold up the others.
    home.stop_at("0.mp3", 100);
    home.until("the next one", |state| {
        states(state) == [Processing, Running, Running, Waiting]
    });
    // It is no longer the user's to pause.
    home.uploads().pause_all();
    home.until("the pause", |state| {
        states(state) == [Processing, Paused, Paused, Paused]
    });
    home.uploads().upload_first(jobs[3]);
    home.until("the first", |state| {
        state.jobs[0].id == jobs[3] && state.jobs[0].state == Running
    });
    home.go_on();
    home.uploads().resume_all();
    home.done(4);
}

#[test]
fn what_was_not_done_waits_for_the_user_after_a_restart() {
    let mut home = Home::new();
    let (a, b) = (home.put("a.mp3", 100), home.put("b.mp3", 200));
    home.stop_at("a.mp3", 60);
    home.stop_at("b.mp3", 200);
    home.add(&[&a, &b]);
    home.until("both", |state| {
        states(state) == [UploadState::Running, UploadState::Processing]
    });
    home.open();
    let state = home.uploads().state();
    assert_eq!(states(&state), [UploadState::Paused, UploadState::Paused]);
    assert_eq!(home.sent().len(), 2);

    // Somebody else has nothing to do with it.
    home.account = UserId(2);
    home.open();
    assert!(home.uploads().state().jobs.is_empty());
    home.account = UserId(1);
    home.open();
    // The service got done with one of them in the meantime.
    home.service
        .change(|shop| shop.drive.push(cloud_file(5, "b.mp3", 200)));
    home.go_on();
    home.uploads().resume_all();
    let state = home.done(2);
    let already = state.finished.iter().filter(|file| file.already);
    assert_eq!(already.count(), 1);
    home.open();
    assert!(home.uploads().state().jobs.is_empty());
}

#[test]
fn a_full_drive_stops_everything_until_there_is_room() {
    let home = Home::new();
    let (large, small) = (home.put("a.mp3", 600), home.put("b.mp3", 10));
    home.service.change(|shop| {
        shop.capacity = 1000;
        shop.drive.push(cloud_file(1, "old.mp3", 500));
    });
    home.add(&[&large, &small]);
    let state = home.stopped(UploadFailureKind::DriveFull);
    assert_eq!(states(&state), [UploadState::Waiting, UploadState::Waiting]);
    assert!(home.sent().is_empty());
    home.service.change(|shop| shop.drive.clear());
    home.uploads().drive_changed();
    assert!(home.done(2).stopped.is_none());

    // The service may know better how much room there is.
    let full = lapis_model::Error::new(ErrorKind::Limit, "full");
    home.service.change(|shop| {
        let refusals = shop.refuse_uploads.entry("c.mp3".into()).or_default();
        refusals.push_back(full.clone());
        refusals.push_back(full.with_notice("太大"));
    });
    home.add(&[&home.put("c.mp3", 20)]);
    home.stopped(UploadFailureKind::DriveFull);
    // The other limit is only about the one file.
    home.uploads().drive_changed();
    let state = home.until("the failure", |state| {
        matches!(state.jobs[0].state, UploadState::Failed(_))
    });
    assert_eq!(failure(&state, 0), UploadFailureKind::TooLarge);
    assert!(state.stopped.is_none());
}

#[test]
fn an_outage_ends_by_itself() {
    let home = Home::new();
    let file = home.put("a.mp3", 100);
    home.service.change(|shop| shop.offline = true);
    home.add(&[&file]);
    home.stopped(UploadFailureKind::Network);
    home.stop_at("a.mp3", 50);
    home.service.change(|shop| shop.offline = false);
    home.until("the upload", |state| {
        states(state) == [UploadState::Running]
    });
    home.service.change(|shop| shop.offline = true);
    home.stopped(UploadFailureKind::Network);
    home.go_on();
    home.service.change(|shop| shop.offline = false);
    home.done(1);
}

#[test]
fn files_that_cannot_go_say_why() {
    let home = Home::new();
    let text = home.put("lyrics.pdf", 10);
    let gone = home.dir.path().join("gone.mp3");
    let refused = home.put("a.mp3", 10);
    let fine = home.put("b.mp3", 10);
    home.service.change(|shop| {
        let error = lapis_model::Error::new(ErrorKind::Refused, "no");
        shop.refuse_uploads
            .insert("a.mp3".into(), [error.with_notice("违规")].into());
    });
    let added = home.add(&[&text, &gone, &refused, &fine, &fine]);
    assert_eq!((added.jobs.len(), added.already), (4, 1));
    let state = home.until("the good one", |state| {
        state.finished.len() == 1
            && states(state)
                .iter()
                .all(|state| matches!(state, UploadState::Failed(_)))
    });
    use UploadFailureKind::{NoFile, NotSupported, Refused};
    let kinds: Vec<_> = (0..3).map(|at| failure(&state, at)).collect();
    assert_eq!(kinds, [NotSupported, NoFile, Refused]);

    // Only what can end better is tried again.
    fs::write(&gone, "here").unwrap();
    home.uploads().retry_all();
    let state = home.until("the lost one", |state| state.finished.len() == 2);
    assert_eq!(state.jobs.len(), 2);
}

#[test]
fn a_cancelled_upload_can_be_taken_back() {
    let home = Home::new();
    let file = home.put("a.mp3", 100);
    home.stop_at("a.mp3", 100);
    let jobs = home.add(&[&file]).jobs;
    home.until("the work", |state| {
        states(state) == [UploadState::Processing]
    });
    home.uploads().cancel(jobs.clone());
    home.until("nothing", |state| state.jobs.is_empty());
    home.go_on();
    assert!(home.service.change(|shop| shop.drive.is_empty()));
    assert!(file.exists());
    home.uploads().restore_jobs(jobs);
    home.done(1);
}

#[test]
fn what_was_asked_for_again_is_not_taken_back_as_well() {
    let home = Home::new();
    let file = home.put("a.mp3", 100);
    home.stop_at("a.mp3", 50);
    let first = home.add(&[&file]).jobs;
    home.sent_up_to(first[0], 50);
    home.uploads().cancel(first.clone());
    home.add(&[&file]);
    home.uploads().restore_jobs(first);
    // After this it is known what came of it.
    home.add(&[]);
    assert_eq!(home.uploads().state().jobs.len(), 1);
}

#[test]
fn nothing_is_sent_while_it_is_held() {
    let home = Home::new();
    let file = home.put("a.mp3", 100);
    home.stop_at("a.mp3", 50);
    let jobs = home.add(&[&file]).jobs;
    home.sent_up_to(jobs[0], 50);
    home.uploads().hold(true);
    home.until("the hold", |state| {
        state.held && states(state) == [UploadState::Waiting]
    });
    home.go_on();
    assert_eq!(home.sent().len(), 1);
    home.uploads().hold(false);
    home.done(1);
}

#[test]
fn a_new_database_gets_everything_again() {
    let mut home = Home::new();
    let file = home.put("a.mp3", 100);
    home.stop_at("a.mp3", 50);
    let jobs = home.add(&[&file]).jobs;
    home.sent_up_to(jobs[0], 50);
    let database = home.uploads().worker.ask(|hub| hub.database().clone());
    testing::damage(&block_on(database).unwrap());
    home.until("the news", |state| {
        matches!(state.opened, Opened::Replaced(_))
    });
    home.open();
    assert_eq!(home.uploads().state().jobs[0].id, jobs[0]);
}
