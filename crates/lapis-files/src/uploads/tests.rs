use std::fs;

use futures_lite::future::block_on;

use super::*;
use crate::{
    testing::{self, Clock, Service, cloud_file},
    transfers::OUTAGE,
    worker::Hub as _,
};

struct Home {
    service: Service,
    clock: Clock,
    account: UserId,
    uploads: Option<Uploads>,
    /// Dropped last, because files in it cannot be deleted while they are open.
    dir: tempfile::TempDir,
}

impl Home {
    fn new() -> Self {
        let mut home = Self {
            dir: tempfile::tempdir().unwrap(),
            service: Service::new(),
            clock: Clock::default(),
            account: UserId(1),
            uploads: None,
        };
        home.open();
        home
    }

    /// Opens the uploads, or closes and reopens them.
    fn open(&mut self) {
        self.uploads = None;
        let config = UploadsConfig {
            database: testing::database(self.dir.path().join("test.db"), SCHEMA),
            cloud: Arc::new(self.service.clone()),
            account: self.account,
            at_once: 2,
        };
        self.uploads = Some(Uploads::build(config, Arc::new(self.clock.clone())));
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

    /// The names of the files for which an upload was started.
    fn sent(&self) -> Vec<String> {
        let name = |upload: &lapis_model::Upload| {
            let name = upload.path.file_name().unwrap();
            name.to_string_lossy().into_owned()
        };
        self.service
            .see(|shop| shop.uploads.iter().map(name).collect())
    }

    #[track_caller]
    fn until(&self, what: &str, is: impl Fn(&UploadsState) -> bool) -> Arc<UploadsState> {
        let uploads = self.uploads();
        testing::until(what, uploads.watch(), || {
            let state = uploads.state();
            if is(&state) { Ok(state) } else { Err(state) }
        })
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
    home.put("deeper/a.mp3", 10);
    home.put("b.FLAC", 20);
    // This has the same name and size as the file before.
    home.put("deeper/b.flac", 20);
    home.put("c.wav", 30);
    home.put("d.ogg", 40);
    home.put("notes.txt", 5);
    // Two pages of other files come first, and one file only has the same name.
    home.service.change(|shop| {
        for (id, name) in ["1.mp3", "2.mp3", "3.mp3"].iter().enumerate() {
            shop.drive.push(cloud_file(id as u64, name, 1));
        }
        shop.drive.push(cloud_file(9, "C.wav", 30));
        shop.drive.push(cloud_file(10, "d.ogg", 41));
    });
    let music = home.dir.path().join("music");
    assert_eq!(home.add(&[&music]).jobs.len(), 5);
    let state = home.done(5);
    let already = state.finished.iter().filter(|file| file.already);
    assert_eq!(already.count(), 2);
    let mut sent = home.sent();
    sent.sort();
    assert_eq!(sent, ["a.mp3", "b.FLAC", "d.ogg"]);

    // The second time, all files are already there.
    home.add(&[&music]);
    home.done(10);
    assert_eq!(home.sent().len(), 3);
}

#[test]
fn the_work_of_the_service_does_not_hold_up_the_others() {
    let home = Home::new();
    let files = [0, 1, 2, 3].map(|n| home.put(&format!("{n}.mp3"), 100 + n));
    home.stop_at("0.mp3", 100);
    (1..4).for_each(|n| home.stop_at(&format!("{n}.mp3"), 50));
    let jobs = home.add(&files.each_ref().map(PathBuf::as_path)).jobs;
    use TransferState::{Paused, Processing, Running, Waiting};
    home.until("the next one", |state| {
        states(state) == [Processing, Running, Running, Waiting]
    });
    // A file that is being processed can no longer be paused.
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
    home.service.until("both uploads to stop", |shop| {
        shop.stopped_uploads.len() == 2
    });
    home.open();
    let state = home.uploads().state();
    assert_eq!(states(&state), [UploadState::Paused, UploadState::Paused]);
    assert_eq!(home.sent().len(), 2);

    // Another account does not see these uploads.
    home.account = UserId(2);
    home.open();
    assert!(home.uploads().state().jobs.is_empty());
    home.account = UserId(1);
    home.open();
    // Meanwhile, the service has finished processing one of the files.
    home.service
        .change(|shop| shop.drive.push(cloud_file(5, "b.mp3", 200)));
    home.go_on();
    home.uploads().resume_all();
    home.done(2);
    assert_eq!(home.sent().len(), 3);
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
    home.stopped(UploadFailureKind::DriveFull);
    assert!(home.sent().is_empty());
    home.service.change(|shop| shop.drive.clear());
    home.uploads().drive_changed();
    assert!(home.done(2).stopped.is_none());

    // The other limit only concerns this one file.
    let error = lapis_model::Error::new(ErrorKind::Limit, "x").with_notice("太大");
    home.service
        .change(|shop| shop.refuse_uploads.insert("c.mp3".into(), [error].into()));
    home.add(&[&home.put("c.mp3", 20)]);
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
    home.clock.pass(OUTAGE);
    home.until("the upload", |state| {
        states(state) == [UploadState::Running]
    });
    home.service.change(|shop| shop.offline = true);
    home.stopped(UploadFailureKind::Network);
    home.go_on();
    home.service.change(|shop| shop.offline = false);
    home.clock.pass(OUTAGE);
    home.done(1);
}

#[test]
fn files_that_cannot_go_do_not_stop_the_others() {
    let home = Home::new();
    let text = home.put("lyrics.pdf", 10);
    let gone = home.dir.path().join("gone.mp3");
    let refused = home.put("a.mp3", 10);
    let fine = home.put("b.mp3", 10);
    home.service.change(|shop| {
        let error = lapis_model::Error::new(ErrorKind::Refused, "no");
        shop.refuse_uploads.insert("a.mp3".into(), [error].into());
    });
    let added = home.add(&[&text, &gone, &refused, &fine, &fine]);
    assert_eq!((added.jobs.len(), added.already), (4, 1));
    let is_failed = |state: &UploadState| matches!(state, UploadState::Failed(_));
    let state = home.until("the good one", |state| {
        state.finished.len() == 1 && states(state).iter().all(is_failed)
    });
    use UploadFailureKind::{NoFile, NotSupported, Refused};
    let kinds = [0, 1, 2].map(|at| failure(&state, at));
    assert_eq!(kinds, [NotSupported, NoFile, Refused]);
}

#[test]
fn a_cancelled_upload_can_be_taken_back() {
    let home = Home::new();
    let file = home.put("a.mp3", 100);
    home.stop_at("a.mp3", 50);
    let jobs = home.add(&[&file]).jobs;
    home.service
        .until("the stop", |shop| shop.stopped_uploads.contains("a.mp3"));
    home.uploads().cancel(jobs.clone());
    // Nothing is restored if the same file was added again.
    let again = home.add(&[&file]).jobs;
    home.uploads().restore_jobs(jobs.clone());
    // The restore request has been handled once this is answered.
    home.add(&[]);
    assert_eq!(home.uploads().state().jobs.len(), 1);
    home.uploads().cancel(again);
    home.until("nothing", |state| state.jobs.is_empty());
    home.uploads().restore_jobs(jobs);
    home.go_on();
    home.done(1);
    assert!(home.service.see(|shop| shop.drive.len() == 1));
}

#[test]
fn a_new_database_gets_everything_again() {
    let mut home = Home::new();
    let file = home.put("a.mp3", 100);
    // Held, because a running upload would be saved at the end anyway.
    home.uploads().hold(true);
    let jobs = home.add(&[&file]).jobs;
    let database = home.uploads().worker.ask(|hub| hub.database().clone());
    testing::damage(&block_on(database).unwrap());
    home.until("the replaced database", |state| {
        matches!(state.opened, Opened::Replaced(_))
    });
    home.open();
    assert_eq!(home.uploads().state().jobs[0].id, jobs[0]);
}
