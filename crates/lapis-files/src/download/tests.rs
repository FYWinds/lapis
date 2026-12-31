use std::{
    fs,
    path::Path,
    thread,
    time::{Duration, Instant},
};

use futures_lite::future::block_on;
use lapis_model::{
    ArtistId, Artwork, CloudFile, Episode, EpisodeId, ErrorKind, Label, PodcastId, PodcastRef,
    SongId, UserId, UserRef,
};

use super::{hub, *};
use crate::{
    Extra, Known,
    label::{NewTags, label},
    loudness::SCHEMA as LOUDNESS,
    ncm::NcmFile,
    note::{Note, NoteKind},
    tags,
    testing::{self, Clock, Service, md5, song},
    transfers::OUTAGE,
};

const COVER: &[u8] = b"\xFF\xD8\xFFcover";

struct Home {
    service: Service,
    clock: Clock,
    settings: DownloadSettings,
    downloads: Option<Downloads>,
    meter: Option<Arc<Meter>>,
    /// Dropped last, because files in it cannot be deleted while they are open.
    dir: tempfile::TempDir,
}

impl Home {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("music");
        // A folder that is created later is only noticed after a while.
        fs::create_dir(&folder).unwrap();
        let mut home = Self {
            settings: DownloadSettings::new(folder),
            dir,
            service: Service::new(),
            clock: Clock::default(),
            downloads: None,
            meter: None,
        };
        home.open();
        home
    }

    fn database(&self) -> Database {
        testing::database(self.dir.path().join("test.db"), SCHEMA)
    }

    /// Opens the downloads, or closes and reopens them.
    fn open(&mut self) {
        (self.downloads, self.meter) = (None, None);
        let service = Arc::new(self.service.clone());
        let loudness = testing::database(self.dir.path().join("loudness.db"), LOUDNESS);
        let meter = Arc::new(Meter::open(loudness));
        self.meter = Some(meter.clone());
        let config = DownloadsConfig {
            database: self.database(),
            sound: service.clone(),
            catalog: service.clone(),
            cloud: service,
            pictures: Arc::new(|address| {
                assert!(
                    address.ends_with("40.jpg?imageView&enlarge=1&quality=100&thumbnail=640y640")
                );
                Box::pin(async { Ok(Bytes::from_static(COVER)) })
            }),
            meter,
            settings: self.settings.clone(),
        };
        self.downloads = Some(Downloads::build(config, Arc::new(self.clock.clone())));
        self.until("the records", |state| state.loaded);
    }

    fn downloads(&self) -> &Downloads {
        self.downloads.as_ref().unwrap()
    }

    fn use_folder(&mut self, name: &str) {
        self.settings.folder = self.dir.path().join(name);
        self.downloads().set_settings(self.settings.clone());
    }

    /// Gives the service a file for a song, a different one for each.
    fn sell(&self, id: u64) -> Vec<u8> {
        let file = testing::mp3(20 + id as u32);
        self.service
            .change(|shop| shop.files.insert(track(id), file.clone().into()));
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

    /// Starts a download that stops at this offset.
    #[track_caller]
    fn begun(&self, id: u64, place: u64) -> JobId {
        self.sell(id);
        self.service
            .change(|shop| shop.stop_at.insert(track(id), place));
        let job = self.add([id])[0];
        let is_there = |shop: &testing::Shop| shop.stopped.contains(&track(id));
        self.service.until("the transfer to stop", is_there);
        job
    }

    fn go_on(&self) {
        self.service.change(|shop| shop.stop_at.clear());
    }

    /// The offsets at which the transfers of a song began.
    fn starts(&self, id: u64) -> Vec<u64> {
        let ranges = self
            .service
            .see(|shop| shop.ranges.get(&track(id)).cloned());
        ranges.iter().flatten().map(|range| range.start).collect()
    }

    /// How often the URL of a song was requested, which may count toward a quota.
    fn asked(&self, id: u64) -> usize {
        self.service
            .see(|shop| shop.asked.get(&track(id)).copied().unwrap_or(0))
    }

    #[track_caller]
    fn until(&self, what: &str, is: impl Fn(&DownloadsState) -> bool) -> Arc<DownloadsState> {
        let downloads = self.downloads();
        testing::until(what, downloads.watch(), || {
            let state = downloads.state();
            if is(&state) { Ok(state) } else { Err(state) }
        })
    }

    #[track_caller]
    fn done(&self, count: usize) -> Arc<DownloadsState> {
        self.until("the files", |state| {
            state.files().len() == count && state.jobs.is_empty()
        })
    }

    #[track_caller]
    fn failed(&self, job: JobId) -> FailureKind {
        let state = self.until("a failure", |state| {
            matches!(state_of(state, job), Some(JobState::Failed(_)))
        });
        match state_of(&state, job) {
            Some(JobState::Failed(failure)) => failure.kind,
            _ => unreachable!(),
        }
    }

    /// The files in the folder, as paths relative to it.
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

    /// Checks that every file is where the state says, and is still the same.
    #[track_caller]
    fn all_here(&self) {
        for file in self.downloads().state().files().iter() {
            let info = tags::read(&file.path).unwrap();
            assert_eq!(info.tags.title, *file.item.title());
            assert_eq!(fs::metadata(&file.path).unwrap().len(), file.size);
        }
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
        let lyrics = "[00:01.00]一\n";
        shop.lyrics.insert(SongId(1), lyrics.into());
    });
    home.add([1]);
    let state = home.done(1);
    assert_eq!(home.files(), ["歌手 - 歌1.lrc", "歌手 - 歌1.mp3"]);
    let file = &state.files()[0];
    let bytes = fs::read(&file.path).unwrap();
    assert!(bytes.windows(sound.len()).any(|window| window == sound));
    let lyrics = fs::read(file.path.with_extension("lrc")).unwrap();
    assert_eq!(lyrics, "[00:01.00]一\n".as_bytes());
    let info = tags::read(&file.path).unwrap();
    assert_eq!(&*info.tags.title, "歌1");
    let noted = Note::parse(&info.note.unwrap()).unwrap().song().unwrap();
    assert_eq!((noted.id, noted.md5), (SongId(1), Some(md5(&sound).into())));
    assert_eq!(tags::cover(&file.path).unwrap().unwrap(), COVER);

    // The song is not downloaded twice.
    let again = home.add_items(vec![Item::Song(song(1, "x"))]);
    assert_eq!((again.jobs.len(), again.already), (0, 1));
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
            ..Label::default()
        };
        shop.labels.insert(track(1), label);
    });
    home.add([1]);
    let state = home.done(1);
    assert_eq!(home.files(), [r"VipSongsDownload\群星\专辑\歌手 - 歌1.ncm"]);
    let file = NcmFile::open(&state.files()[0].path).unwrap();
    assert_eq!(file.cover().unwrap().unwrap(), COVER);
    let noted = Note::parse(file.note().unwrap()).unwrap().song().unwrap();
    assert_eq!(noted.id, SongId(1));
    // The audio inside has the tags, but not the note, which comes before it.
    let mut inside = vec![0; file.size() as usize];
    file.read_at(0, &mut inside).unwrap();
    assert!(inside.windows(sound.len()).any(|window| window == sound));
    let path = home.dir.path().join("inside.mp3");
    fs::write(&path, inside).unwrap();
    let info = tags::read(&path).unwrap();
    assert_eq!((&*info.tags.title, info.note), ("歌1", None));
}

#[test]
fn episodes_and_cloud_files_are_downloaded_too() {
    let home = Home::new();
    let episode = Episode {
        id: EpisodeId(5),
        title: "节目".into(),
        artwork: Artwork::None,
        podcast: PodcastRef {
            id: PodcastId(6),
            title: "播客".into(),
            artwork: Artwork::None,
        },
        host: Some(UserRef {
            id: UserId(7),
            name: "主播".into(),
            avatar: Artwork::None,
        }),
        play_count: 9,
        mark: None,
        number: Some(3),
        published_at: None,
        duration: Duration::from_secs(60),
        description: None,
        songs: Vec::new(),
    };
    let cloud = |id, matched, name: &str| CloudFile {
        matched,
        ..testing::cloud_file(id, name, 0)
    };
    home.service.change(|shop| {
        for track in [Track::Episode(EpisodeId(5)), track(1), track(2)] {
            shop.files.insert(track, testing::mp3(11).into());
        }
    });
    home.add_items(vec![
        Item::Episode(episode),
        Item::Cloud(cloud(1, true, "a.MP3")),
        // Not everything after a dot is an extension.
        Item::Cloud(cloud(2, false, "01. A Title?")),
    ]);
    let state = home.done(3);
    let path = |track| state.file_of(track).unwrap().path.clone();
    let episode = path(Track::Episode(EpisodeId(5)));
    assert!(episode.ends_with(r"电台节目\主播 - 节目.mp3"));
    let note = tags::read(&episode).unwrap().note.unwrap();
    let noted = Note::parse(&note).unwrap().episode().unwrap();
    assert_eq!((noted.id, noted.podcast.id), (EpisodeId(5), PodcastId(6)));

    // The user's own file only gets the note, or nothing if it is not matched.
    assert!(path(track(1)).ends_with("歌手 - a.MP3.MP3"));
    let info = tags::read(&path(track(1))).unwrap();
    let noted = Note::parse(&info.note.unwrap()).unwrap().song().unwrap();
    assert_eq!(noted.id, SongId(1));
    assert!(path(track(2)).ends_with("歌手 - 01. A Title？.mp3"));
    assert_eq!(fs::read(path(track(2))).unwrap(), testing::mp3(11));
}

// Transfers.

#[test]
fn a_transfer_that_breaks_is_taken_up_where_it_was() {
    let home = Home::new();
    home.sell(1);
    home.service.change(|shop| {
        let places = [0, 20_000, 20_000, 300_001];
        shop.break_at.insert(track(1), places.into());
        // Fails too often at the same offset.
        shop.break_at.insert(track(2), [5000; 6].into());
    });
    home.add([1]);
    home.done(1);
    assert_eq!(home.starts(1), [0, 0, 20_000, 20_000, 300_001]);
    home.sell(2);
    let job = home.add([2])[0];
    assert_eq!(home.failed(job), FailureKind::Service);
    home.downloads().retry_all();
    home.done(2);
    // The URL is still valid, and the data received before was not loaded again.
    assert_eq!((home.asked(1), home.asked(2)), (1, 1));
    assert_eq!(home.starts(2).last(), Some(&5000));
}

#[test]
fn an_address_that_stops_working_is_renewed() {
    let home = Home::new();
    home.sell(1);
    home.service.change(|shop| shop.expired = 1);
    home.add([1]);
    home.done(1);
    assert_eq!(home.asked(1), 2);
    // The number of new URLs is limited.
    home.service.change(|shop| shop.expired = u64::MAX);
    home.sell(2);
    let job = home.add([2])[0];
    assert_eq!(home.failed(job), FailureKind::Service);
}

#[test]
fn a_download_goes_on_after_a_restart() {
    let mut home = Home::new();
    let job = home.begun(1, 100_000);
    home.open();
    let state = home.downloads().state();
    assert_eq!(state_of(&state, job), Some(JobState::Paused));
    home.go_on();
    // Adding the song again resumes its download.
    assert_eq!(home.add([1]), [job]);
    home.done(1);
    assert_eq!(home.starts(1), [0, 100_000]);
}

#[test]
fn bytes_that_did_not_get_to_the_disk_are_loaded_again() {
    let mut home = Home::new();
    let job = home.begun(1, 100_000);
    home.downloads = None;
    let part = home.settings.folder.join(format!(".lapis/{}.part", job.0));
    let file = fs::File::options().write(true).open(part).unwrap();
    file.set_len(60_000).unwrap();
    drop(file);
    home.open();
    home.go_on();
    home.downloads().resume_all();
    home.done(1);
    assert_eq!(home.starts(1), [0, 0]);
}

#[test]
fn a_file_that_is_not_right_is_not_kept() {
    let home = Home::new();
    home.sell(1);
    let wrong = || Some("00".repeat(16));
    home.service.change(|shop| {
        shop.digests.insert(track(1), [wrong(), wrong()].into());
    });
    let job = home.add([1])[0];
    assert_eq!(home.failed(job), FailureKind::Damaged);
    assert!(home.files().iter().all(|file| file.starts_with(".lapis")));
    assert!(home.downloads().state().files().is_empty());
}

#[test]
fn only_a_few_are_loaded_at_once() {
    let mut home = Home::new();
    home.service.change(|shop| {
        shop.stop_at.extend((1..=6).map(|id| (track(id), 10_000)));
    });
    (1..=6).for_each(|id| drop(home.sell(id)));
    let jobs = home.add(1..=6);
    let running = |state: &DownloadsState| -> Vec<usize> {
        let is_running = |job: &JobId| state_of(state, *job) == Some(JobState::Running);
        (1..=6).filter(|at| is_running(&jobs[at - 1])).collect()
    };
    home.until("three running", |state| running(state) == [1, 2, 3]);
    // The last download makes room.
    home.downloads().load_first(jobs[5]);
    home.until("the chosen one", |state| running(state) == [1, 2, 6]);
    home.settings.at_once = 1;
    home.downloads().set_settings(home.settings.clone());
    home.until("one running", |state| running(state) == [6]);
    home.downloads().hold(true);
    home.until("none running", |state| {
        state.held && running(state).is_empty()
    });
    home.go_on();
    home.downloads().hold(false);
    // One at a time, in the order of the list.
    let state = home.done(6);
    let order: Vec<_> = state.files().iter().map(|file| file.item.track()).collect();
    assert_eq!(order, [6, 1, 2, 3, 4, 5].map(track));
}

#[test]
fn a_failure_may_only_be_about_one_song() {
    let home = Home::new();
    home.sell(1);
    home.service.change(|shop| {
        let refused = Error::new(ErrorKind::Refused, "x");
        shop.refuse.insert(track(1), [refused].into());
        shop.sizes.insert(track(2), u64::MAX);
    });
    assert_eq!(home.failed(home.add([1])[0]), FailureKind::NotOffered);
    home.sell(2);
    assert_eq!(home.failed(home.add([2])[0]), FailureKind::Service);
    home.sell(3);
    home.service.change(|shop| shop.trial = true);
    assert_eq!(home.failed(home.add([3])[0]), FailureKind::NotOffered);
    assert_eq!(home.downloads().state().stopped, None);
}

#[test]
fn nothing_is_asked_for_after_the_limit() {
    let home = Home::new();
    let fail = |id, kind| {
        home.sell(id);
        let error = Error::new(kind, "x");
        home.service
            .change(|shop| shop.refuse.insert(track(id), [error].into()));
        home.add([id])[0]
    };
    let job = fail(1, ErrorKind::Limit);
    assert_eq!(home.failed(job), FailureKind::Limit);
    home.sell(2);
    let waiting = home.add([2])[0];
    let state = home.downloads().state();
    assert_eq!(state.stopped.as_ref().unwrap().kind, FailureKind::Limit);
    assert_eq!(state_of(&state, waiting), Some(JobState::Waiting));
    assert_eq!(home.asked(2), 0);
    home.downloads().retry_all();
    home.done(2);

    let job = fail(3, ErrorKind::SignedOut);
    let state = home.until("the stop", |state| state.stopped.is_some());
    assert_eq!(state_of(&state, job), Some(JobState::Waiting));
    home.downloads().hold(false);
    home.done(3);
}

#[test]
fn everything_waits_for_the_network() {
    let home = Home::new();
    (1..=3).for_each(|id| drop(home.sell(id)));
    home.service.change(|shop| shop.offline = true);
    let job = home.add([1])[0];
    // The number of retries is limited.
    (0..3).for_each(|_| home.clock.pass(OUTAGE));
    assert_eq!(home.failed(job), FailureKind::Network);

    let jobs = home.add([2, 3]);
    home.until("the stop", |state| {
        let mut jobs = jobs.iter().map(|job| state_of(state, *job));
        state.stopped.is_some() && jobs.all(|state| state == Some(JobState::Waiting))
    });
    home.service.change(|shop| shop.offline = false);
    home.clock.pass(OUTAGE);
    home.until("both", |state| state.files().len() == 2);
}

#[test]
fn nothing_is_asked_for_without_a_place_for_it() {
    let mut home = Home::new();
    home.sell(1);
    let check = |path: &Path| block_on(check_folder(path)).map_err(|failure| failure.kind);
    assert_eq!(check(Path::new(r"C:\")), Err(FailureKind::NoPermission));
    let fresh = home.dir.path().join("a/b");
    assert_eq!(check(&fresh), Ok(()));
    assert_eq!(fs::read_dir(&fresh).unwrap().count(), 0);

    fs::write(home.dir.path().join("file"), "").unwrap();
    home.use_folder("file/music");
    home.failed(home.add([1])[0]);
    assert_eq!(home.asked(1), 0);
    home.use_folder("music");
    home.downloads().retry_all();
    home.done(1);
}

#[test]
fn a_cancelled_download_leaves_nothing() {
    let mut home = Home::new();
    let job = home.begun(1, 100_000);
    home.downloads().cancel(vec![job]);
    home.clock.pass(hub::REGRET);
    // The partial data has been discarded once this is answered.
    home.add([]);
    home.go_on();
    home.downloads().restore_jobs(vec![job]);
    home.done(1);
    assert_eq!(home.starts(1), [0, 0]);

    // Closing also discards the data of canceled downloads.
    let job = home.begun(2, 100_000);
    home.downloads().cancel(vec![job]);
    // The transfer has released its files once this is answered.
    home.add([]);
    home.downloads = None;
    assert_eq!(home.files(), ["歌手 - 歌1.mp3"]);
}

// Records.

#[test]
fn a_new_database_gets_everything_again() {
    let mut home = Home::new();
    home.sell(1);
    home.add([1]);
    let file = home.done(1).files()[0].id;
    let job = home.begun(2, 10_000);
    let database = home.downloads().worker.ask(|hub| hub.database().clone());
    testing::damage(&block_on(database).unwrap());
    home.until("the replaced database", |state| {
        matches!(state.opened, Opened::Replaced(_))
    });
    home.open();
    let state = home.downloads().state();
    assert_eq!((state.jobs[0].id, state.files()[0].id), (job, file));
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
         BEGIN SELECT RAISE(ABORT, 'simulated failure'); END",
    );
    home.add([1]);
    home.done(1);
    run(&home, "DROP TRIGGER refuse");
    // The second time, the record has been saved.
    for _ in 0..2 {
        home.open();
        let state = home.downloads().state();
        assert_eq!((state.jobs.len(), state.files().len()), (0, 1));
    }
    assert_eq!(home.files().len(), 1);
}

#[test]
fn records_of_the_first_version_are_read() {
    let mut home = Home::new();
    home.downloads = None;
    let song = |id: u64| {
        format!(
            r#"{{"Song":{{"id":{id},"title":"a","subtitle":null,
                "artists":[{{"id":0,"name":"x"}},{{"id":20,"name":"y"}},{{"id":0,"name":"z"}}],
                "album":{{"id":0,"name":"b","artwork":"None"}},
                "duration":{{"secs":61,"nanos":0}},"released_at":null,
                "access":{{"play":"Playable","greyed":false,"tag":null,"best":null}}}}}}"#
        )
        // The records were written without line breaks.
        .replace("\n                ", "")
    };
    let job = format!(
        r#"{{"state":"Paused","place":3,"size":100,"item":{},"quality":"exhigh","md5":null,
            "part":"part","done":50,"last_step":null,"replaces":null}}"#,
        song(1)
    );
    let file = format!(
        r#"{{"id":7,"item":{},"quality":"lossless","path":"a.mp3","size":5,"format":"mp3",
            "sealed":false,"bitrate":320000,"gain":-1.5,"peak":null,"finished_at":1,
            "untagged":false}}"#,
        song(2)
    );
    let written = home.database().run(move |database| {
        records::put(database, "download_jobs", 6, &job)?;
        records::put(database, "download_files", 7, &file)?;
        database.execute_batch(
            "DROP TABLE download_found;
            UPDATE schema_versions SET version = 1 WHERE name = 'downloads'",
        )
    });
    block_on(written).unwrap();
    home.open();
    let state = home.downloads().state();
    assert_eq!(state.jobs[0].id, JobId(6));
    assert_eq!(state.files()[0].id, DownloadId(7));
    for item in [&state.jobs[0].item, &state.files()[0].item] {
        let Item::Song(song) = &**item else {
            panic!("{item:?}");
        };
        let artists: Vec<_> = song.artists.iter().map(|artist| artist.id).collect();
        assert_eq!(artists, [None, Some(ArtistId(20)), None]);
        assert_eq!(song.album.id, None);
    }
}

// Finished files.

#[test]
fn files_of_the_user_are_not_replaced() {
    let home = Home::new();
    let mine = ["feat. 歌.mp3", "feat. 歌 (1).mp3", "feat. 歌 (2).lrc"]
        .map(|name| home.settings.folder.join(format!("歌手 - {name}")));
    for path in &mine {
        fs::write(path, "mine").unwrap();
    }
    for id in [1, 2] {
        home.sell(id);
        home.service
            .change(|shop| shop.lyrics.insert(SongId(id), "[00:01]x".into()));
    }
    let items = [1, 2].map(|id| Item::Song(song(id, "feat. 歌")));
    home.add_items(items.into());
    home.done(2);
    assert_eq!(
        home.files(),
        [
            "歌手 - feat. 歌 (1).mp3",
            "歌手 - feat. 歌 (2).lrc",
            "歌手 - feat. 歌 (2).mp3",
            "歌手 - feat. 歌 (3).lrc",
            "歌手 - feat. 歌 (3).mp3",
            "歌手 - feat. 歌.mp3",
        ]
    );
    for path in &mine {
        assert_eq!(fs::read(path).unwrap(), b"mine");
    }
}

#[test]
fn lyrics_of_the_user_stay_where_they_are() {
    let home = Home::new();
    for id in 1..=2 {
        home.sell(id);
        home.service
            .change(|shop| shop.lyrics.insert(SongId(id), "[00:01]x".into()));
    }
    let mine = home.settings.folder.join("歌手 - 歌1.lrc");
    fs::write(&mine, "mine").unwrap();
    home.add([1, 2]);
    let state = home.done(2);
    let ids: Vec<_> = state.files().iter().map(|file| file.id).collect();
    block_on(home.downloads().remove(ids.clone(), true)).unwrap();
    assert_eq!(home.files(), ["歌手 - 歌1.lrc"]);
    assert_eq!(fs::read(&mine).unwrap(), b"mine");

    // A file that is no longer in the bin does not stop the others from being
    // restored.
    let lost = state.file_of(track(1)).unwrap();
    paths::unrecycle(vec![((), lost.path.to_path_buf())]);
    fs::remove_file(&lost.path).unwrap();
    let failed = block_on(home.downloads().restore(ids)).unwrap();
    assert_eq!((failed.len(), failed[0].0), (1, lost.id));
    home.until("the missing file", |state| {
        state.file_of(track(1)).is_none() && state.file_of(track(2)).is_some()
    });
    assert_eq!(
        home.files(),
        ["歌手 - 歌1.lrc", "歌手 - 歌2.lrc", "歌手 - 歌2.mp3"]
    );
}

#[test]
fn files_can_be_removed_and_loaded_again() {
    let mut home = Home::new();
    home.sell(1);
    home.add([1]);
    let old = home.done(1).files()[0].id;

    // The file in the new quality replaces the old one.
    block_on(home.downloads().redo(vec![old], Some(Quality::Lossless))).unwrap();
    let state = home.until("the new file", |state| {
        state.jobs.is_empty() && state.files().iter().all(|new| new.id != old)
    });
    let file = state.files()[0].clone();
    assert_eq!(file.quality, Quality::Lossless);
    assert_eq!(home.files(), ["歌手 - 歌1.mp3"]);

    let kept = block_on(home.downloads().remove(vec![file.id], true)).unwrap();
    assert!(kept.is_empty() && home.files().is_empty());
    assert!(home.downloads().state().files().is_empty());
    let failed = block_on(home.downloads().restore(vec![file.id])).unwrap();
    assert!(failed.is_empty());
    assert_eq!(home.files().len(), 1);
    assert_eq!(home.downloads().state().files().len(), 1);

    // Someone else deletes the file.
    fs::remove_file(&file.path).unwrap();
    home.open();
    home.until("the missing file", |state| state.files()[0].missing);
    assert_eq!(home.add([1]).len(), 1);
    home.until("the new file", |state| {
        state.jobs.is_empty() && state.files().len() == 1 && !state.files()[0].missing
    });
}

// Moving to another folder.

impl Home {
    /// Moves all files into the folder from the settings and waits for the end.
    #[track_caller]
    fn move_all(&self) -> Moving {
        // Earlier requests have started once this is answered.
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
}

#[test]
fn files_go_along_into_another_folder() {
    // Within a disk, and to another disk.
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
        let old = home.settings.folder.clone();
        let mine = old.join(r"群星\专辑\歌手 - 歌3.lrc");
        fs::write(&mine, "mine").unwrap();

        // Until they are moved, the files are played from the old folder.
        home.use_folder(new);
        home.until("the folder", |state| state.elsewhere().len() == 3);
        home.all_here();
        // A name that is taken, and a song that is being played.
        let taken = home.settings.folder.join(r"群星\专辑\歌手 - 歌1.lrc");
        fs::create_dir_all(taken.parent().unwrap()).unwrap();
        fs::write(&taken, "mine").unwrap();
        let state = home.downloads().state();
        let playing = crate::AudioFile::open(&state.file_of(track(3)).unwrap().path).unwrap();

        let moving = home.move_all();
        assert_eq!((moving.moved, moving.failed.len()), (3, 0), "{new}");
        let mut sound = vec![0; playing.size() as usize];
        assert_eq!(playing.read_at(0, &mut sound).unwrap(), sound.len());
        home.all_here();
        assert_eq!(
            home.files(),
            [
                r"VipSongsDownload\群星\专辑\歌手 - 歌2.ncm",
                r"群星\专辑\歌手 - 歌1 (1).lrc",
                r"群星\专辑\歌手 - 歌1 (1).mp3",
                r"群星\专辑\歌手 - 歌1.lrc",
                r"群星\专辑\歌手 - 歌3.mp3",
            ]
        );
        // The files of the user are still there, and empty directories are gone.
        assert_eq!(fs::read(&taken).unwrap(), b"mine");
        assert_eq!(fs::read(&mine).unwrap(), b"mine");
        assert!(!old.join("VipSongsDownload").exists());

        home.open();
        let state = home.downloads().state();
        assert!(state.moving.is_none() && state.elsewhere().is_empty());
        home.all_here();
    }
}

#[test]
fn a_file_that_cannot_go_stays() {
    use std::os::windows::fs::OpenOptionsExt;
    const READ: u32 = 1;

    let mut home = Home::new();
    (1..=2).for_each(|id| drop(home.sell(id)));
    home.add([1, 2]);
    let state = home.done(2);
    let file = state.file_of(track(1)).unwrap().clone();
    // Others may read the file, but not delete it.
    let mut options = fs::File::options();
    let options = options.read(true).share_mode(READ);
    let open = options.open(&file.path).unwrap();
    home.use_folder(paths::OTHER_DISK);
    let moving = home.move_all();
    assert_eq!((moving.moved, moving.failed.len()), (1, 1));
    assert_eq!(moving.failed[0].0, file.id);
    let state = home.downloads().state();
    assert_eq!(state.file_of(track(1)).unwrap().path, file.path);
    assert_eq!(home.files(), ["歌手 - 歌2.mp3"]);
    home.all_here();

    drop(open);
    assert!(home.move_all().failed.is_empty());
    assert_eq!(home.files().len(), 2);
    home.all_here();
}

/// If the original cannot be deleted, the copy is deleted again. In between, the
/// list still shows the copy.
#[test]
fn a_file_is_not_missing_while_its_move_is_undone() {
    let home = Home::new();
    home.sell(1);
    home.add([1]);
    let id = home.done(1).files()[0].id;
    let copy: Arc<Path> = home.dir.path().join("deleted.mp3").into();
    let missing = home.downloads().worker.ask_async(async move |hub| {
        for file in hub.lists().files.edit() {
            let file = Arc::make_mut(file);
            file.moving = Some(mover::Step::To(copy.clone()));
            file.path = copy.clone();
        }
        hub.clone().check_files().await;
        Ok(hub.file(id).unwrap().missing)
    });
    assert!(!block_on(missing).unwrap());
}

#[test]
fn a_move_goes_on_after_a_restart() {
    let mut home = Home::new();
    (1..=5).for_each(|id| drop(home.sell(id)));
    home.add(1..=5);
    let files = home.done(5).files().clone();
    let old = home.settings.folder.clone();
    let new = home.dir.path().join("new");
    fs::create_dir_all(new.join(".lapis")).unwrap();
    home.downloads = None;
    // As after a power failure: the first file has been moved, the second is in
    // both places, the third is only partly copied, the fourth has a file of the
    // user at its target, and the fifth is still waiting.
    let to = |at: usize| new.join(files[at].path.file_name().unwrap());
    fs::rename(&files[0].path, to(0)).unwrap();
    fs::copy(&files[1].path, to(1)).unwrap();
    let half = new.join(format!(".lapis/{}.move", files[2].id.0));
    fs::write(&half, "half").unwrap();
    let mine = vec![7; files[3].size as usize];
    fs::write(to(3), &mine).unwrap();
    let steps = files.iter().enumerate().map(|(at, file)| {
        let mut row = serde_json::to_value(&**file).unwrap();
        row["moving"] = match at {
            4 => "Waiting".into(),
            _ => serde_json::json!({ "To": to(at) }),
        };
        (file.id.0, row.to_string())
    });
    let saved = records::save(&home.database(), hub::FILES, steps.collect());
    block_on(saved).unwrap();

    home.settings.folder = new.clone();
    home.open();
    let state = home.downloads().state();
    let moving = state.moving.as_ref().unwrap();
    assert_eq!((&moving.state, moving.left), (&MoveState::Paused, 3));
    assert!(!half.exists() && !files[1].path.exists());
    home.all_here();
    home.downloads().resume_move();
    assert_eq!(home.moved().moved, 3);
    home.all_here();
    assert_eq!(home.files().len(), 6);
    assert_eq!(fs::read(to(3)).unwrap(), mine);
    assert_eq!(fs::read_dir(old).unwrap().count(), 0);
}

#[test]
fn a_move_can_be_interrupted_in_the_middle_of_a_file() {
    let mut home = Home::new();
    (1..=5).for_each(|id| drop(home.sell(id)));
    home.add(1..=5);
    let old = home.done(5).files().clone();
    home.use_folder(paths::OTHER_DISK);
    home.until("the folder", |state| state.elsewhere().len() == 5);
    let ids: Vec<_> = old.iter().map(|file| file.id).collect();
    home.downloads().move_files(ids.clone());
    let new = home.settings.folder.clone();
    home.until("the first one", |state| {
        state.files().iter().any(|file| file.path.starts_with(&new))
    });
    // The next file is needed for something else.
    let kept = block_on(home.downloads().remove(vec![ids[1]], true)).unwrap();
    assert!(kept.is_empty());
    home.downloads().pause_move();
    home.until("the pause", |state| {
        state.moving.as_ref().unwrap().state != MoveState::Running
    });
    home.all_here();
    // Every file is in one place only.
    let count = |home: &Home| {
        let there = old.iter().filter(|file| file.path.exists());
        home.files().len() + there.count()
    };
    assert_eq!(count(&home), 4);
    home.downloads().resume_move();
    home.downloads().cancel_move();
    let state = home.until("the end", |state| state.moving.is_none());
    assert_eq!(state.files().len(), 4);
    home.all_here();
    assert_eq!(count(&home), 4);
}

#[test]
fn what_is_on_its_way_ends_up_in_the_new_folder() {
    let mut home = Home::new();
    home.sell(1);
    home.add([1]);
    home.done(1);
    home.begun(2, 300_000);
    let old = home.settings.folder.clone();
    home.use_folder("new");
    assert_eq!(home.move_all().moved, 1);
    home.go_on();
    home.done(2);
    assert_eq!(home.files(), ["歌手 - 歌1.mp3", "歌手 - 歌2.mp3"]);
    // It continued where it had stopped, from the same URL.
    assert_eq!((home.asked(2), home.starts(2)), (1, vec![0, 300_000]));
    assert_eq!(fs::read_dir(old).unwrap().count(), 0);
}

// Files in the folder that were not downloaded here.

impl Home {
    /// Creates a file like the ones saved by the official client.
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
        // The file only appears in the folder once it is complete.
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
        let name = |path: &Path| path.file_name().unwrap().to_string_lossy().into_owned();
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

    fn upgrade(&self, id: u64) -> Vec<JobId> {
        let songs = vec![upgrade(id)];
        block_on(self.downloads().upgrade(songs, Quality::Lossless)).unwrap()
    }

    fn upgrade_quietly(&self, id: u64) {
        let downloads = self.downloads();
        downloads.upgrade_quietly(upgrade(id), Quality::Lossless, None);
    }
}

fn upgrade(id: u64) -> Upgrade {
    Upgrade {
        item: Item::Song(song(id, &format!("歌{id}"))),
        from: Quality::Standard,
    }
}

#[test]
fn files_of_the_services_client_are_downloads() {
    let mut home = Home::new();
    let path = home.put_noted("a.mp3", 1, &testing::mp3(10));
    home.put_noted("VipSongsDownload/b.flac", 2, &testing::flac(60));
    home.put("mine.mp3", &testing::mp3(10), "");
    fs::write(home.settings.folder.join("video.mp4"), "?").unwrap();
    let state = home.listed(&["a.mp3", "b.flac"]);
    home.others(&["mine.mp3"]);
    let id = state.file_of(track(1)).unwrap().id;
    // The song is already downloaded.
    let again = home.add_items(vec![Item::Song(song(1, "x"))]);
    assert_eq!((again.jobs.len(), again.already), (0, 1));
    home.open();
    let state = home.listed(&["a.mp3", "b.flac"]);
    assert_eq!(state.file_of(track(1)).unwrap().id, id);

    // Files that others delete or change are noticed.
    fs::remove_file(&path).unwrap();
    home.listed(&["b.flac"]);
    home.put_noted("mine.mp3", 3, &testing::mp3(11));
    home.listed(&["b.flac", "mine.mp3"]);
    // The best file of a song is listed, and the next best once that is gone.
    let better = home.put_noted("better.flac", 3, &testing::flac(60));
    home.listed(&["b.flac", "better.flac"]);
    home.others(&["mine.mp3"]);
    fs::remove_file(better).unwrap();
    home.listed(&["b.flac", "mine.mp3"]);
}

#[test]
fn a_file_put_back_during_a_look_stays_the_same() {
    let home = Home::new();
    home.put_noted("a.mp3", 1, &testing::mp3(10));
    let id = home.listed(&["a.mp3"]).files()[0].id;
    let folder = home.settings.folder.clone();
    let after = home.downloads().worker.ask_async(async move |hub| {
        hub.remove(&[id], true).await;
        let known = hub.begin_look();
        let look = found::look(&folder, &known);
        hub.clone().restore(vec![id]).await;
        hub.end_look(folder, look);
        Ok(hub.file(id).is_some())
    });
    assert!(block_on(after).unwrap());
}

#[test]
fn what_was_taken_off_the_list_does_not_come_up_again() {
    let mut home = Home::new();
    home.sell(2);
    home.add([2]);
    home.done(1);
    let path = home.put_noted("a.mp3", 1, &testing::mp3(10));
    let state = home.listed(&["a.mp3", "歌手 - 歌2.mp3"]);
    let ids: Vec<_> = state.files().iter().map(|file| file.id).collect();
    block_on(home.downloads().remove(ids.clone(), true)).unwrap();
    assert!(!path.exists());
    block_on(home.downloads().restore(ids)).unwrap();
    home.put_noted("c.mp3", 3, &testing::mp3(10));
    let state = home.listed(&["a.mp3", "c.mp3", "歌手 - 歌2.mp3"]);

    let unwanted = [1, 2].map(|id| state.file_of(track(id)).unwrap().id);
    block_on(home.downloads().remove(unwanted.into(), false)).unwrap();
    home.listed(&["c.mp3"]);
    // Renaming the file does not bring it back.
    fs::rename(&path, path.with_file_name("b.mp3")).unwrap();
    home.put_noted("d.mp3", 4, &testing::mp3(10));
    home.listed(&["c.mp3", "d.mp3"]);
    home.open();
    home.put_noted("e.mp3", 5, &testing::mp3(10));
    home.listed(&["c.mp3", "d.mp3", "e.mp3"]);

    // It comes back when the user adds the song again.
    let again = home.add_items(vec![Item::Song(song(1, "x"))]);
    assert_eq!((again.jobs.len(), again.already), (0, 1));
    home.listed(&["b.mp3", "c.mp3", "d.mp3", "e.mp3"]);
}

#[test]
fn an_upgrade_takes_the_place_of_the_old_file() {
    let home = Home::new();
    home.sell(1);
    let path = home.put_noted("official.mp3", 1, &testing::mp3(10));
    fs::write(path.with_extension("lrc"), "[00:01]x").unwrap();
    home.listed(&["official.mp3"]);
    assert_eq!(home.upgrade(1).len(), 1);
    home.listed(&["歌手 - 歌1.mp3"]);
    assert_eq!(home.files(), ["歌手 - 歌1.mp3"]);
    // The song already has the requested quality.
    assert!(home.upgrade(1).is_empty());
}

#[test]
fn a_file_in_another_place_stays_when_there_is_a_better_one() {
    let mut home = Home::new();
    home.sell(1);
    let old = home.put_noted("a.mp3", 1, &testing::mp3(10));
    home.listed(&["a.mp3"]);
    home.use_folder("other");
    home.upgrade(1);
    home.listed(&["歌手 - 歌1.mp3"]);
    assert!(old.exists());
}

#[test]
fn an_upgrade_that_is_none_changes_nothing() {
    let mut home = Home::new();
    // With one download at a time, each one starts when the previous one ends.
    home.settings.at_once = 1;
    home.downloads().set_settings(home.settings.clone());
    (1..=3).for_each(|id| drop(home.sell(id)));
    home.service
        .change(|shop| shop.most = Some(Quality::Standard));
    home.put_noted("a.mp3", 1, &testing::mp3(10));
    home.listed(&["a.mp3"]);
    let job = home.upgrade(1)[0];
    assert_eq!(home.failed(job), FailureKind::NotBetter);
    home.downloads().cancel(vec![job]);
    home.upgrade_quietly(1);
    home.add([2]);
    home.listed(&["a.mp3", "歌手 - 歌2.mp3"]);
    assert_eq!(home.asked(1), 2);
    // The upgrade is not tried again.
    home.upgrade_quietly(1);
    home.add([3]);
    home.listed(&["a.mp3", "歌手 - 歌2.mp3", "歌手 - 歌3.mp3"]);
    assert_eq!(home.asked(1), 2);
}

#[test]
fn nobody_sees_a_quiet_upgrade() {
    let home = Home::new();
    home.sell(1);
    home.put_noted("a.mp3", 1, &testing::mp3(10));
    home.listed(&["a.mp3"]);
    home.service
        .change(|shop| shop.stop_at.insert(track(1), 10_000));
    home.upgrade_quietly(1);
    home.service
        .until("the transfer", |shop| shop.stopped.contains(&track(1)));
    assert!(home.downloads().state().jobs.is_empty() && home.downloads().progress().is_empty());
    home.go_on();
    home.listed(&["歌手 - 歌1.mp3"]);
}

// Additional tags.

fn tag(path: &Path, key: lofty::tag::ItemKey) -> Option<String> {
    use lofty::file::TaggedFileExt;
    let file = lofty::read_from_path(path).unwrap();
    file.primary_tag()?.get_string(key).map(Into::into)
}

#[test]
fn downloads_have_tags_for_other_players() {
    use lofty::tag::ItemKey::*;

    let mut home = Home::new();
    home.service.change(|shop| {
        let lyrics = "{\"t\":0,\"c\":[{\"tx\":\"作曲: \"},{\"tx\":\"甲\"}]}\n[00:01.00]一";
        shop.lyrics.insert(SongId(1), lyrics.into());
    });
    (1..=5).for_each(|id| drop(home.sell(id)));
    home.add(1..=3);
    let state = home.done(3);
    // All of them are on the same album.
    assert_eq!(home.service.see(|shop| shop.albums), 1);
    let path = |state: &DownloadsState, id| state.file_of(track(id)).unwrap().path.clone();
    let first = path(&state, 1);
    assert_eq!(tag(&first, AlbumArtist).unwrap(), "群星");
    assert_eq!(tag(&first, ReplayGainTrackGain).unwrap(), "-1.50 dB");
    assert_eq!(tag(&first, ReplayGainTrackPeak).unwrap(), "0.500000");
    assert_eq!(tag(&first, Composer).unwrap(), "甲");
    assert_eq!(tag(&first, UnsyncLyrics).unwrap(), "[00:01.00]一");
    // The lyrics file is the same as from the official client.
    let lyrics = fs::read_to_string(first.with_extension("lrc")).unwrap();
    assert!(lyrics.starts_with('{'));

    // The rest is written if the album cannot be loaded.
    home.service.change(|shop| shop.fail_albums = true);
    home.open();
    home.add([4]);
    let state = home.until("the fourth file", |state| state.files().len() == 4);
    assert_eq!(tag(&path(&state, 4), AlbumArtist), None);
    assert!(tag(&path(&state, 4), ReplayGainTrackGain).is_some());

    home.settings.extra_tags = false;
    home.downloads().set_settings(home.settings.clone());
    home.add([5]);
    let state = home.until("the fifth file", |state| state.files().len() == 5);
    assert_eq!(tag(&path(&state, 5), ReplayGainTrackGain), None);
    assert_eq!(home.service.see(|shop| shop.albums), 2);
}

impl Home {
    fn untagged(&self) -> Vec<(DownloadId, Result<Untagged, Failure>)> {
        let state = self.downloads().state();
        let ids = state.files().iter().map(|file| file.id).collect();
        block_on(self.downloads().untagged(ids)).unwrap()
    }

    fn add_tags(&self, file: DownloadId) -> Result<bool, Failure> {
        let mut tags = ExtraTags::default();
        tags.set_song(&song(1, "歌"));
        tags.set_loudness(-3.0, None);
        block_on(self.downloads().add_tags(file, tags)).unwrap()
    }

    fn copies(&self) -> usize {
        let parts = self.settings.folder.join(".lapis");
        fs::read_dir(parts).map_or(0, Iterator::count)
    }

    fn loudness(&self, path: &Path) -> Option<f32> {
        let loudness = match self.meter.as_ref().unwrap().loudness(path) {
            Known::Loudness(loudness) => loudness,
            Known::Soon(answer) => block_on(answer.recv()).ok(),
        };
        loudness.map(|loudness| loudness.integrated)
    }
}

#[test]
fn a_file_that_is_needed_stays_where_it_is() {
    let mut home = Home::new();
    home.put_noted("sub/a.mp3", 1, &testing::mp3(3));
    let id = home.listed(&["a.mp3"]).files()[0].id;
    home.use_folder("other");
    home.until("the folder", |state| state.elsewhere() == [id]);
    let tell = |held: bool| {
        let done = home.downloads().worker.ask_async(async move |hub| {
            if held {
                hub.lists().held.insert(id);
            } else {
                hub.release(id);
            }
            Ok(())
        });
        block_on(done).unwrap();
    };

    // The move and the other task both wait for the file, the move first.
    tell(true);
    home.downloads().move_files(vec![id]);
    let target = home.settings.folder.join("sub");
    let begun = Instant::now();
    while !target.exists() {
        assert!(begun.elapsed() < Duration::from_secs(10));
        thread::sleep(Duration::from_millis(5));
    }
    thread::sleep(Duration::from_millis(100));
    let kept = home.downloads().worker.ask_async(async move |hub| {
        hub.keep_from_moving(&[id]).await;
        Ok(hub.file(id).map(|file| file.path.clone()))
    });
    tell(false);
    let path = block_on(kept).unwrap().unwrap();
    home.until("the end of the move", |state| {
        let moving = state.moving.as_ref();
        moving.is_none_or(|moving| moving.state == MoveState::Done)
    });
    assert_eq!(home.downloads().state().files()[0].path, path);
    assert!(path.exists());
}

#[test]
fn a_file_with_more_tags_is_still_the_same() {
    use std::os::windows::fs::MetadataExt;

    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NOT_CONTENT_INDEXED,
    };

    let mut home = Home::new();
    // Has no padding, so its size changes.
    let sound = testing::audio("sweep-cbr.mp3");
    let path = home.put_noted("a.mp3", 1, &sound);
    fs::write(path.with_extension("lrc"), "[00:01]x").unwrap();
    paths::set_attributes(
        &path,
        FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED,
    )
    .unwrap();
    let mut state = home.listed(&["a.mp3"]);
    for _ in 0..2 {
        let file = state.file_of(track(1)).unwrap().clone();
        assert!(file.takes_tags());
        let loudness = home.loudness(&path).unwrap();
        let before = fs::metadata(&path).unwrap();
        let untagged = home.untagged();
        let [(id, Ok(missing))] = &untagged[..] else {
            panic!("{untagged:?}");
        };
        assert_eq!(
            (*id, missing.lyrics.as_deref()),
            (file.id, Some("[00:01]x"))
        );
        let is_first = missing.missing.contains(&Extra::Gain);
        assert!(missing.missing.contains(&Extra::Composer));

        // It is being played.
        let playing = crate::AudioFile::open(&path).unwrap();
        assert_eq!(home.add_tags(file.id).unwrap(), is_first);
        let mut start = [0; 100];
        playing.read_at(playing.size() - 228, &mut start).unwrap();
        assert_eq!(start, sound[sound.len() - 100..]);

        let after = fs::metadata(&path).unwrap();
        // Other programs read the file again if this time has changed.
        assert_eq!(after.last_write_time() > before.last_write_time(), is_first);
        assert_eq!(after.creation_time(), before.creation_time());
        let attributes = |meta: &fs::Metadata| meta.file_attributes() | FILE_ATTRIBUTE_ARCHIVE;
        assert_eq!(attributes(&after), attributes(&before));
        assert_eq!(after.len() != before.len(), is_first);
        // Measuring again would take a request.
        let meter = home.meter.as_ref().unwrap();
        assert!(matches!(meter.loudness(&path), Known::Loudness(Some(_))));
        assert_eq!(home.loudness(&path), Some(loudness));
        assert_eq!(home.copies(), 0);

        // The same is true after a restart and another look at the folder.
        home.open();
        home.put_noted("b.mp3", 2, &sound);
        state = home.listed(&["a.mp3", "b.mp3"]);
        let again = state.file_of(track(1)).unwrap();
        assert_eq!(
            (again.id, again.size, again.finished_at, again.gain),
            (file.id, after.len(), file.finished_at, None)
        );
        home.others(&[]);
        let meter = home.meter.as_ref().unwrap();
        assert!(matches!(meter.loudness(&path), Known::Loudness(Some(_))));
        fs::remove_file(home.settings.folder.join("b.mp3")).unwrap();
        state = home.listed(&["a.mp3"]);
    }
    assert_eq!(tags::read(&path).unwrap().gain, Some(-3.0));
}

#[test]
fn a_file_that_cannot_be_tagged_stays_as_it_was() {
    use std::os::windows::fs::OpenOptionsExt;
    const READ: u32 = 1;

    let mut home = Home::new();
    let path = home.put_noted("a.mp3", 1, &testing::mp3(3));
    let id = home.listed(&["a.mp3"]).files()[0].id;
    let old = fs::read(&path).unwrap();
    let kind = |home: &Home| home.add_tags(id).unwrap_err().kind;

    // Another program does not let go of it.
    for share in [READ, 0] {
        let mut options = fs::File::options();
        let open = options.read(true).share_mode(share).open(&path).unwrap();
        assert_eq!(kind(&home), FailureKind::InUse);
        drop(open);
        assert_eq!(fs::read(&path).unwrap(), old);
    }
    let protect = |on| {
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(on);
        fs::set_permissions(&path, permissions).unwrap();
    };
    protect(true);
    assert_eq!(kind(&home), FailureKind::NoPermission);
    protect(false);
    assert_eq!((fs::read(&path).unwrap(), home.copies()), (old.clone(), 0));

    // The program was stopped while it made a copy.
    home.downloads = None;
    let parts = home.settings.folder.join(".lapis");
    fs::create_dir_all(&parts).unwrap();
    fs::write(parts.join(format!("{}.tags", id.0)), "half").unwrap();
    home.open();
    home.until("the old copy to go", |_| true);
    let gone = home.downloads().worker.ask_async(async |hub| {
        hub.sweep().await;
        Ok(())
    });
    block_on(gone).unwrap();
    assert_eq!(home.copies(), 0);
    assert_eq!(home.add_tags(id), Ok(true));

    // The tag is damaged, or the file is gone.
    fs::write(
        &path,
        [b"ID3\x03\0\0\0\0\0\x0Agarbage!!!", &old[..]].concat(),
    )
    .unwrap();
    assert_eq!(kind(&home), FailureKind::Damaged);
    assert!(matches!(&home.untagged()[..], [(_, Err(_))]));
    fs::remove_file(&path).unwrap();
    assert_eq!(kind(&home), FailureKind::NoFolder);
    assert_eq!(home.copies(), 0);
}
