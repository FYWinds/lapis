use std::{fs, os::windows::fs::OpenOptionsExt, path::Path, time::SystemTime};

use futures_lite::future::block_on;

use super::*;
use crate::{
    ExtraTags,
    label::{NewTags, label},
    note::{Note, NoteKind},
    testing::{self, Service, song},
};

struct Home {
    music: PathBuf,
    library: Option<Library>,
    /// Dropped last, because files in it cannot be deleted while they are open.
    dir: tempfile::TempDir,
}

impl Home {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let music = dir.path().join("music");
        fs::create_dir(&music).unwrap();
        Self {
            dir,
            music,
            library: None,
        }
    }

    fn put(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.music.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }

    /// Creates an MP3 file that is not too short to be listed.
    fn put_song(&self, name: &str, tags: &NewTags) -> PathBuf {
        let bare = self.dir.path().join("bare");
        fs::write(&bare, testing::mp3(31)).unwrap();
        let path = self.put(name, b"");
        label(&bare, &path, tags).unwrap();
        path
    }

    fn database(&self) -> Database {
        testing::database(self.dir.path().join("test.db"), SCHEMA)
    }

    fn open(&mut self, options: LibraryOptions) -> &Library {
        self.library = None;
        let database = self.database();
        let preferences = Arc::new(Preferences::open(self.dir.path()));
        const NEVER: Duration = Duration::from_hours(1);
        let pace = Pace {
            settle: Duration::ZERO,
            show: NEVER,
            look: NEVER,
            gap: Duration::ZERO,
        };
        self.library
            .insert(Library::build(database, preferences, options, pace))
    }

    fn library(&self) -> &Library {
        self.library.as_ref().unwrap()
    }

    /// Opens the library, adds the folder and waits for the scan.
    fn start(&mut self, options: LibraryOptions) -> Arc<LibraryState> {
        self.open(options);
        block_on(self.library().add_folder(&self.music)).unwrap();
        self.library().settled()
    }
}

/// Without a watcher, so that nothing happens on its own.
fn quiet() -> LibraryOptions {
    LibraryOptions {
        watch: false,
        ..LibraryOptions::default()
    }
}

impl Library {
    #[track_caller]
    fn until(&self, what: &str, is: impl Fn(&LibraryState) -> bool) -> Arc<LibraryState> {
        testing::until(what, self.watch(), || {
            let state = self.state();
            if is(&state) { Ok(state) } else { Err(state) }
        })
    }

    /// Waits for the requested scans.
    #[track_caller]
    fn settled(&self) -> Arc<LibraryState> {
        // Earlier requests have been handled once this is answered.
        block_on(self.ask(|_| Ok(()))).unwrap();
        self.until("the end of the scan", |state| {
            state.loaded && state.scan.is_none()
        })
    }

    #[track_caller]
    fn scanned(&self) -> Arc<LibraryState> {
        self.scan(None);
        self.settled()
    }
}

fn titles(state: &LibraryState) -> Vec<String> {
    let songs = state.songs.all().iter();
    let mut titles: Vec<_> = songs.map(|song| song.tags.title.to_string()).collect();
    titles.sort();
    titles
}

fn ids(state: &LibraryState) -> Vec<FileId> {
    state.songs.all().iter().map(|song| song.id).collect()
}

fn by_title(state: &LibraryState, title: &str) -> Arc<LocalSong> {
    let mut songs = state.songs.all().iter();
    let found = songs.find(|song| &*song.tags.title == title);
    found.unwrap_or_else(|| panic!("no {title}")).clone()
}

fn named(title: &'static str) -> NewTags<'static> {
    NewTags {
        title,
        artist: "歌手",
        album: "专辑",
        ..NewTags::default()
    }
}

/// A match chosen by the user.
fn chosen(id: u64) -> Online {
    Online::Song(OnlineSong::new(&song(id, "x"), MatchedBy::User))
}

#[test]
fn songs_are_found_and_remembered() {
    let mut home = Home::new();
    let first = home.put_song(
        "a/1.mp3",
        &NewTags {
            number: 2,
            ..named("一")
        },
    );
    home.put_song(
        "a/2.MP3",
        &NewTags {
            number: 1,
            ..named("二")
        },
    );
    let kind = NoteKind::Song;
    let json = r#"{"musicId":"7","musicName":"n","artist":[["歌手","1"],["乙","2"]]}"#.into();
    let note = Note { kind, json }.text();
    home.put_song(
        "b/c/3.mp3",
        &NewTags {
            artist: "歌手/乙",
            note: Some(&note),
            ..named("三")
        },
    );
    home.put("录音 04.flac", &testing::flac(100));
    home.put("short.flac", &testing::flac(20));
    home.put("bad.mp3", b"nothing");
    home.put("cover.jpg", b"nothing");
    let state = home.start(quiet());
    let again = block_on(home.library().add_folder(home.music.join("a/.."))).unwrap_err();
    assert_eq!(again.kind, ErrorKind::Duplicate);
    assert_eq!(titles(&state), ["一", "三", "二", "录音 04"]);
    assert_eq!(state.songs.unplayable().len(), 1);
    let song = state.songs.of_online(SongId(7)).unwrap();
    assert_eq!(&*song.tags.title, "三");
    assert_eq!(song.online.song().unwrap().by, MatchedBy::File);

    // The songs in one directory form an album, in album order.
    let albums = state.songs.albums();
    let songs = albums[1].songs.iter().map(|song| &*song.tags.title);
    assert_eq!(songs.collect::<Vec<_>>(), ["二", "一"]);
    let artists = state.songs.artists();
    let counts: Vec<_> = artists.iter().map(|a| (&*a.name, a.songs.len())).collect();
    assert_eq!(counts, [("", 1), ("乙", 1), ("歌手", 3)]);

    // Unchanged files are not read again. If this one was, its title would differ.
    let before = ids(&state);
    let modified = fs::metadata(&first).unwrap().modified().unwrap();
    let mut bytes = fs::read(&first).unwrap();
    let at = bytes.windows(2).position(|w| w == [0x00, 0x4E]).unwrap();
    bytes[at + 1] = 0x4F;
    fs::write(&first, bytes).unwrap();
    let file = fs::File::options().write(true).open(&first).unwrap();
    file.set_modified(modified).unwrap();
    drop(file);
    let state = home.open(quiet()).scanned();
    assert_eq!(titles(&state), ["一", "三", "二", "录音 04"]);
    assert_eq!(ids(&state), before);
}

#[test]
fn what_is_known_of_a_song_stays_with_it() {
    let mut home = Home::new();
    let path = home.put_song("a.mp3", &named("旧"));
    let other = home.put_song("b.mp3", &named("乙"));
    let state = home.start(quiet());
    let (id, other_id) = (by_title(&state, "旧").id, by_title(&state, "乙").id);
    let library = home.library();
    library.set_online(vec![(id, chosen(5)), (other_id, chosen(6))]);

    // Only the album changes, so it is still the same song.
    home.put_song(
        "a.mp3",
        &NewTags {
            album: "新专辑",
            ..named("旧")
        },
    );
    let file = fs::File::options().write(true).open(&path).unwrap();
    let later = SystemTime::now() + Duration::from_secs(10);
    file.set_modified(later).unwrap();
    drop(file);
    let song = by_title(&library.scanned(), "旧");
    assert_eq!((song.id, &*song.tags.album), (id, "新专辑"));
    assert_eq!(song.online, chosen(5));

    // The same file now contains another song.
    home.put_song("a.mp3", &named("新"));
    let song = by_title(&library.scanned(), "新");
    assert_eq!((song.id, &song.online), (id, &Online::Unknown));

    // The file disappears and comes back.
    let away = home.dir.path().join("away.mp3");
    fs::rename(&other, &away).unwrap();
    let state = library.scanned();
    assert_eq!(by_title(&state, "乙").state, FileState::Missing);
    assert!(state.songs.of_online(SongId(6)).is_none());
    fs::rename(&away, &other).unwrap();
    assert_eq!(by_title(&library.scanned(), "乙").state, FileState::Here);

    // The file is renamed and moved.
    let moved = home.music.join("deeper/c.mp3");
    fs::create_dir(home.music.join("deeper")).unwrap();
    fs::rename(&other, &moved).unwrap();
    library.scanned();
    let state = home.open(quiet()).settled();
    let song = by_title(&state, "乙");
    assert_eq!((song.id, &*song.path), (other_id, &*moved));
    assert_eq!((ids(&state).len(), &song.online), (2, &chosen(6)));

    // The file leaves the folder, so only the user can tell where it is.
    fs::rename(&moved, &away).unwrap();
    let library = home.library();
    library.scanned();
    block_on(library.relocate(other_id, &away)).unwrap();
    let song = by_title(&home.open(quiet()).settled(), "乙");
    assert_eq!((song.id, song.state), (other_id, FileState::Here));
    assert_eq!(song.online, chosen(6));
}

#[test]
fn a_folder_that_is_away_comes_back_with_its_songs() {
    let mut home = Home::new();
    home.put_song("a.mp3", &named("甲"));
    let before = home.start(quiet());
    let (folder, id) = (before.folders[0].id, before.songs.all()[0].id);
    let library = home.library();

    let away = home.dir.path().join("away");
    fs::rename(&home.music, &away).unwrap();
    let state = library.scanned();
    assert!(state.songs.all().is_empty() && !state.folders[0].here);
    assert_eq!(state.songs.away().len(), 1);
    fs::rename(&away, &home.music).unwrap();
    assert_eq!(ids(&library.scanned()), [id]);

    library.remove_folder(folder);
    let state = library.settled();
    assert!(state.folders.is_empty() && state.songs.all().is_empty());
    block_on(library.restore_folder(folder)).unwrap();
    assert_eq!(ids(&library.settled()), [id]);
}

#[test]
fn a_scan_that_was_stopped_misses_nothing() {
    let mut home = Home::new();
    home.put_song("a.mp3", &named("甲"));
    home.start(quiet());
    let stopped = home.library().ask(|core| {
        core.scan(None);
        core.stop_scan();
        Ok(())
    });
    block_on(stopped).unwrap();
    assert!(home.library().settled().songs.missing().is_empty());
}

#[test]
fn folders_are_known_as_long_as_one_of_the_two_files_is() {
    let mut home = Home::new();
    home.put_song("a.mp3", &named("甲"));
    let before = ids(&home.start(quiet()));
    home.library = None;
    let settings = home.dir.path().join("settings.toml");
    let written = fs::read_to_string(&settings).unwrap();

    // The settings are damaged and cannot be read at all.
    fs::write(&settings, [0xFF, 0, 0xFF]).unwrap();
    assert_eq!(ids(&home.open(quiet()).settled()), before);
    home.library = None;
    let again = Preferences::open(home.dir.path()).get();
    assert_eq!(again.library.folders, [home.music.clone()]);

    // The settings are missing only once, which must not delete the records.
    fs::remove_file(&settings).unwrap();
    assert!(home.open(quiet()).settled().folders.is_empty());
    home.library = None;
    fs::write(&settings, &written).unwrap();
    assert_eq!(ids(&home.open(quiet()).settled()), before);

    home.library = None;
    fs::write(home.dir.path().join("test.db"), "not a database").unwrap();
    let state = home.open(quiet()).scanned();
    assert!(matches!(state.opened, Opened::Replaced(_)));
    assert_eq!(titles(&state), ["甲"]);
}

#[test]
fn folders_can_be_inside_each_other_and_places_left_out() {
    let mut home = Home::new();
    home.put_song("a.mp3", &named("甲"));
    home.put_song("inner/b.mp3", &named("乙"));
    home.put_song("downloads/c.mp3", &named("丙"));
    let state = home.start(LibraryOptions {
        excluded: vec![home.music.join("downloads")],
        ..quiet()
    });
    assert_eq!(titles(&state), ["乙", "甲"]);
    let (outer, id) = (state.folders[0].id, by_title(&state, "乙").id);

    let library = home.library();
    let inner = block_on(library.add_folder(home.music.join("inner"))).unwrap();
    let state = library.settled();
    assert_eq!(state.songs.all().len(), 2);
    assert_eq!(by_title(&state, "乙").folder, inner);
    library.remove_folder(inner);
    let song = by_title(&library.settled(), "乙");
    assert_eq!((song.folder, song.id), (outer, id));

    library.set_options(quiet());
    assert_eq!(titles(&library.settled()), ["丙", "乙", "甲"]);
}

#[test]
fn some_files_of_an_excluded_place_can_be_there() {
    let mut home = Home::new();
    home.put_song("a.mp3", &named("甲"));
    let loose = home.put_song("downloads/b.mp3", &named("乙"));
    let taken = home.put_song("downloads/c.mp3", &named("丙"));
    let elsewhere = home.put_song("old/d.mp3", &named("丁"));
    let downloads = home.music.join("downloads");
    let options = |files: &[&PathBuf]| LibraryOptions {
        excluded: vec![downloads.clone()],
        taken: vec![elsewhere.as_path().into()],
        loose: Some(Loose {
            folder: downloads.clone(),
            files: files.iter().map(|path| path.as_path().into()).collect(),
        }),
        ..quiet()
    };
    let has =
        |titles_wanted: &'static [&str]| move |state: &LibraryState| titles(state) == titles_wanted;
    home.start(options(&[&loose]));
    let state = home
        .library()
        .until("each of them once", has(&["乙", "甲"]));
    assert_eq!(state.folders.len(), 1);
    let id = by_title(&state, "乙").id;

    let library = home.open(LibraryOptions {
        loose: None,
        ..options(&[])
    });
    // The list of loose files is not known yet.
    assert_eq!(titles(&library.scanned()), ["乙", "甲"]);
    library.set_options(options(&[&loose, &taken]));
    let state = library.until("the added file", has(&["丙", "乙", "甲"]));
    assert_eq!(by_title(&state, "乙").id, id);
    library.set_options(options(&[&taken]));
    library.until("the removed file", has(&["丙", "甲"]));
}

#[test]
fn changes_are_followed_as_they_happen() {
    let mut home = Home::new();
    let first = home.put_song("a.mp3", &named("甲"));
    let id = home.start(LibraryOptions::default()).songs.all()[0].id;
    let library = home.library();

    let second = home.put_song("new/b.mp3", &named("乙"));
    let has = |title: &'static str| {
        move |state: &LibraryState| {
            let mut songs = state.songs.all().iter();
            songs.any(|song| &*song.tags.title == title && song.state == FileState::Here)
        }
    };
    library.until("the new song", has("乙"));
    fs::rename(&first, home.music.join("z.mp3")).unwrap();
    library.until("the renamed song", |state| {
        let song = state.songs.get(id).unwrap();
        song.state == FileState::Here && song.path.ends_with("z.mp3")
    });
    // A whole directory is moved out and back in.
    let away = home.dir.path().join("away");
    fs::rename(second.parent().unwrap(), &away).unwrap();
    library.until("the missing song", |state| state.songs.missing().len() == 1);
    fs::rename(&away, second.parent().unwrap()).unwrap();
    library.until("the song that is back", has("乙"));
}

// Sheets.

const SHEET: &str = "TITLE \"测试专辑\"\nFILE \"disc.flac\" WAVE\n\
    TRACK 01 AUDIO\nTITLE \"一\"\nINDEX 01 00:00:00\n\
    TRACK 02 AUDIO\nTITLE \"二\"\nINDEX 01 00:20:00\n";

#[test]
fn a_sheet_takes_the_place_of_its_file() {
    let mut home = Home::new();
    let audio = home.put("disc.flac", &testing::flac(300));
    let sheet = home.put("disc.cue", SHEET.as_bytes());
    let state = home.start(quiet());
    // The first song is short, but it is part of an album.
    assert_eq!(titles(&state), ["一", "二"]);
    let song = by_title(&state, "二");
    assert_eq!(song.duration.unwrap().as_secs(), 280);
    let library = home.library();
    let sound = block_on(library.sound(song.id)).unwrap();
    assert_eq!((&*sound.path, sound.start.as_secs()), (&*audio, 20));

    // Removing one song does not delete the file they all share.
    let kept = block_on(library.remove(vec![song.id], true)).unwrap();
    assert!(kept.is_empty() && audio.exists());
    assert_eq!(titles(&library.scanned()), ["一"]);

    fs::remove_file(sheet).unwrap();
    let state = library.scanned();
    assert_eq!(by_title(&state, "disc").state, FileState::Here);
}

#[test]
fn a_sheet_keeps_its_songs_while_the_audio_cannot_be_read() {
    let mut home = Home::new();
    let audio = home.put("disc.flac", &testing::flac(300));
    home.put("disc.cue", SHEET.as_bytes());
    let before = ids(&home.start(quiet()));
    assert_eq!(before.len(), 2);
    // The audio is locked, so nothing else can read it.
    let mut options = fs::File::options();
    let held = options.read(true).share_mode(0).open(&audio).unwrap();
    home.put("disc.cue", format!("{SHEET}\n").as_bytes());
    assert_eq!(ids(&home.library().scanned()), before);
    drop(held);
    assert_eq!(ids(&home.library().scanned()), before);
}

#[test]
fn the_audio_of_a_sheet_can_come_later() {
    let mut home = Home::new();
    home.start(LibraryOptions::default());
    let library = home.library();
    // The audio exists, but another program is still writing it.
    let audio = home.music.join("disc.flac");
    let mut options = fs::File::options();
    let options = options.write(true).create_new(true).share_mode(0);
    let held = options.open(&audio).unwrap();
    home.put("disc.cue", SHEET.as_bytes());
    // This file is read after the sheet, or together with it.
    home.put_song("a.mp3", &named("甲"));
    library.until("the other song", |state| titles(state) == ["甲"]);
    drop(held);
    fs::write(&audio, testing::flac(300)).unwrap();
    library.until("the songs of the sheet", |state| {
        titles(state) == ["一", "二", "甲"]
    });
}

#[test]
fn songs_can_be_taken_off_the_list() {
    let mut home = Home::new();
    let path = home.put_song("a.mp3", &named("甲"));
    let id = home.start(quiet()).songs.all()[0].id;
    let library = home.library();
    block_on(library.remove(vec![id], false)).unwrap();
    assert!(library.state().songs.all().is_empty() && path.exists());
    // The song stays removed even when its file changes.
    home.put_song(
        "a.mp3",
        &NewTags {
            number: 12,
            ..named("甲")
        },
    );
    assert!(library.scanned().songs.all().is_empty());
    let library = home.open(quiet());
    assert!(library.settled().songs.all().is_empty());
    block_on(library.restore(vec![id])).unwrap();
    library.until("the song", |state| ids(state) == [id]);

    // Recycle the file as well, and restore it.
    let kept = block_on(library.remove(vec![id], true)).unwrap();
    assert_eq!((kept, path.exists()), (Vec::new(), false));
    assert!(library.scanned().songs.all().is_empty());
    block_on(library.restore(vec![id])).unwrap();
    assert!(path.exists());
    library.until("the song", |state| {
        let song = state.songs.get(id);
        song.is_some_and(|song| song.state == FileState::Here)
    });
}

// The service.

#[test]
fn the_service_does_not_overrule_the_user() {
    let mut home = Home::new();
    home.put_song("a.mp3", &named("甲"));
    home.put_song("b.mp3", &named("乙"));
    home.put_song("c.mp3", &named("丙"));
    let state = home.start(quiet());
    let service = Service::new();
    service.change(|shop| {
        for (id, title) in [(1, "甲"), (2, "乙")] {
            shop.known.insert(title.into(), song(id, title));
        }
    });
    let library = home.library();
    let nothing = |title| vec![(by_title(&state, title).id, Online::Nothing)];
    // The user decides on one song before the request, and on one during it.
    library.set_online(nothing("乙"));
    let known = library.identify(Arc::new(service), library.settled().songs.all());
    library.set_online(nothing("甲"));
    assert_eq!(block_on(known), Ok(1));
    let state = library.settled();
    assert_eq!(by_title(&state, "甲").online, Online::Nothing);
    assert_eq!(by_title(&state, "乙").online, Online::Nothing);
    assert!(by_title(&state, "丙").asked);
}

#[test]
fn the_service_is_left_alone_when_it_does_not_answer() {
    let mut home = Home::new();
    home.put_song("a.mp3", &named("甲"));
    let state = home.start(quiet());
    let songs = vec![state.songs.all()[0].clone(); BATCH * 5];
    let service = Service::new();
    let ask = |failures: usize| {
        service.change(|shop| {
            shop.identified.clear();
            let broken = Error::new(ErrorKind::Server, "broken");
            shop.fail_identify = vec![broken; failures].into();
        });
        let answer = block_on(home.library().identify(Arc::new(service.clone()), &songs));
        (answer.is_ok(), service.change(|shop| shop.identified.len()))
    };
    service.change(|shop| shop.known.insert("甲".into(), song(1, "甲")));
    // A single failure only affects the songs of that request.
    assert_eq!(ask(1), (true, 5));
    assert_eq!(ask(3), (false, 3));
}

// Records.

#[test]
fn a_new_database_gets_everything_again() {
    let mut home = Home::new();
    home.put_song("a.mp3", &named("甲"));
    let id = home.start(quiet()).songs.all()[0].id;
    let library = home.library();
    library.set_online(vec![(id, Online::Nothing)]);
    let database = block_on(library.ask(|core| Ok(core.database().clone()))).unwrap();
    testing::damage(&database);
    drop(database);
    let song = home.open(quiet()).settled().songs.all()[0].clone();
    assert_eq!((song.id, &song.online), (id, &Online::Nothing));
}

#[test]
fn records_of_the_first_version_are_read() {
    let mut home = Home::new();
    let path = home.put_song("a.mp3", &named("甲"));
    let state = home.start(quiet());
    let (folder, id) = (state.folders[0].id, state.songs.all()[0].id);
    home.library = None;
    // Without the file, the song can only come from the records.
    fs::remove_file(&path).unwrap();
    let place = serde_json::to_string(&home.music).unwrap();
    let folder_record = format!(r#"{{"path":{place},"scanned_at":null,"removed":false}}"#);
    let path = serde_json::to_string(&path).unwrap();
    let record = format!(
        r#"{{"folder":{},"path":{path},"part":0,"size":5,"modified":1,"added_at":1,
            "hidden":false,"missing":false,"content":{{"Song":{{"info":{{"format":"mp3",
            "sealed":false,"tags":{{"title":"甲"}},"duration":null,"bitrate":128000,
            "note":null,"problem":null}},"cue":null}}}},"online":{{"Song":{{"id":5,"title":"x",
            "artists":[],"album":{{"id":3,"name":"b","artwork":"None"}},
            "duration":{{"secs":61,"nanos":0}},"by":"User"}}}},"asked":false}}"#,
        folder.0
    );
    let written = home.database().run(move |file| {
        records::put(file, "library_folders", folder.0, &folder_record)?;
        records::put(file, "library_files", id.0, &record)
    });
    block_on(written).unwrap();
    let state = home.open(quiet()).scanned();
    let song = &state.songs.all()[0];
    assert_eq!((song.id, song.state), (id, FileState::Missing));
    assert_eq!(song.online.song().unwrap().id, SongId(5));
}

#[test]
fn records_that_are_not_understood_stay() {
    let mut home = Home::new();
    home.put_song("a.mp3", &named("甲"));
    let id = home.start(quiet()).songs.all()[0].id;
    home.library = None;
    let record = |home: &Home, change: Option<&str>| {
        let change = change.map(str::to_owned);
        block_on(home.database().run(move |file| {
            if let Some(record) = change {
                records::put(file, "library_files", id.0, &record)?;
            }
            let record = "SELECT record FROM library_files WHERE id = ?";
            file.query_row(record, [id.0 as i64], |row| row.get::<_, String>(0))
        }))
        .unwrap()
    };
    let known = record(&home, None);
    // A record as a later version might write it.
    let later = known.replace("\"Unknown\"", "{\"Later\":1}");
    assert_ne!(later, known);
    record(&home, Some(&later));
    // Meanwhile, the file is read again and gets a new record.
    let state = home.open(quiet()).scanned();
    assert_eq!(titles(&state), ["甲"]);
    assert_ne!(ids(&state), [id]);
    home.library = None;
    assert_eq!(record(&home, None), later);
    // Once the record can be parsed again, the song is back, and only once.
    record(&home, Some(&known));
    assert_eq!(ids(&home.open(quiet()).settled()), [id]);
}

#[test]
fn what_did_not_play_once_is_read_again() {
    let mut home = Home::new();
    let sounds = concat!(env!("CARGO_MANIFEST_DIR"), "/../lapis-audio/tests/audio");
    let sound = fs::read(Path::new(sounds).join("he.m4a")).unwrap();
    home.put("a.m4a", &sound);
    let options = || LibraryOptions {
        min_duration: Duration::ZERO,
        ..quiet()
    };
    let before = ids(&home.start(options()));
    home.library = None;
    // The record as it was saved before HE-AAC could be decoded.
    let changed = home.database().run(|file| {
        file.execute_batch(
            "UPDATE schema_versions SET version = 3 WHERE name = 'library';
            INSERT INTO library_files VALUES (999, 'not understood')",
        )?;
        file.execute(
            r#"UPDATE library_files
                SET record = replace(record, '"problem":null', '"problem":"unsupported"')
                WHERE id != 999"#,
            [],
        )
    });
    assert_eq!(block_on(changed).unwrap(), 1);
    assert_eq!(ids(&home.open(options()).scanned()), before);
}

#[test]
fn an_album_stays_together_when_some_files_have_more_tags() {
    let mut home = Home::new();
    let note = |id| {
        let json = format!(r#"{{"musicId":"{id}","albumId":"30","album":"专辑"}}"#);
        let kind = NoteKind::Song;
        Note { kind, json }.text()
    };
    let mut extra = ExtraTags::default();
    extra.set_album_artists(&[song(1, "x").artists[0].clone()]);
    let (one, two) = (note(1), note(2));
    home.put_song(
        "a/1.mp3",
        &NewTags {
            note: Some(&one),
            ..named("一")
        },
    );
    home.put_song(
        "b/2.mp3",
        &NewTags {
            note: Some(&two),
            extra: Some(&extra),
            ..named("二")
        },
    );
    home.put_song("a/3.mp3", &named("三"));
    let state = home.start(quiet());
    let albums = state.songs.albums();
    let mut counts: Vec<_> = albums.iter().map(|album| album.songs.len()).collect();
    counts.sort();
    // Nothing tells to which album of this name the third song belongs.
    assert_eq!(counts, [1, 2]);
}
