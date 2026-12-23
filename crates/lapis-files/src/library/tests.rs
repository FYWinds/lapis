use std::{
    fs,
    path::Path,
    time::{Instant, SystemTime},
};

use futures_lite::future::block_on;
use lapis_model::{AlbumId, Artwork, Origin};

use super::*;
use crate::{
    label::{NewTags, label},
    note::{Note, NoteKind},
    testing::{self, Service, song},
};

struct Home {
    dir: tempfile::TempDir,
    library: Option<Library>,
}

impl Home {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("music")).unwrap();
        Self { dir, library: None }
    }

    fn music(&self) -> PathBuf {
        self.dir.path().join("music")
    }

    fn put(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.music().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }

    /// An MP3 file of a bit more than a minute.
    fn put_song(&self, name: &str, tags: &NewTags) -> PathBuf {
        let bare = self.dir.path().join("bare");
        fs::write(&bare, testing::mp3(61)).unwrap();
        let path = self.put(name, b"");
        label(&bare, &path, tags).unwrap();
        path
    }

    fn open(&mut self, options: LibraryOptions) -> &Library {
        self.library = None;
        let database = Database::open(self.dir.path().join("test.db"), [SCHEMA]);
        let preferences = Arc::new(Preferences::open(self.dir.path()));
        let pace = Pace {
            settle: Duration::from_millis(50),
            gap: Duration::from_millis(1),
        };
        self.library
            .insert(Library::build(database, preferences, options, pace))
    }
}

/// Nothing happens by itself.
fn quiet() -> LibraryOptions {
    LibraryOptions {
        watch: false,
        ..LibraryOptions::default()
    }
}

impl Library {
    #[track_caller]
    fn until(&self, what: &str, is: impl Fn(&LibraryState) -> bool) -> Arc<LibraryState> {
        let start = Instant::now();
        loop {
            let state = self.state();
            if is(&state) {
                return state;
            }
            assert!(start.elapsed().as_secs() < 20, "never came: {what}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Waits for the scans that were asked for.
    #[track_caller]
    fn settled(&self) -> Arc<LibraryState> {
        // The core has seen the question before it answers this.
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

fn note(id: u64, artists: &str) -> String {
    let json = format!(
        r#"{{"musicId":"{id}","musicName":"n","artist":{artists},"albumId":"9","album":"专辑"}}"#
    );
    let kind = NoteKind::Song;
    Note { kind, json }.text()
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
    let marked = note(7, r#"[["歌手","1"],["乙","2"]]"#);
    home.put_song(
        "b/c/3.mp3",
        &NewTags {
            artist: "歌手/乙",
            note: Some(&marked),
            ..named("三")
        },
    );
    home.put("录音 04.flac", &testing::flac(100));
    home.put("short.flac", &testing::flac(20));
    home.put("bad.mp3", b"nothing");
    home.put("old.wma", b"nothing");
    home.put("cover.jpg", b"nothing");
    let music = home.music();
    let library = home.open(quiet());
    let folder = block_on(library.add_folder(&music)).unwrap();
    let again = block_on(library.add_folder(music.join("a/.."))).unwrap_err();
    assert_eq!(again.kind, ErrorKind::Duplicate);

    let state = library.settled();
    assert_eq!(titles(&state), ["一", "三", "二", "录音 04"]);
    assert_eq!(state.songs.unplayable().len(), 2);
    let unnamed = state.songs.unnamed();
    assert_eq!(unnamed.len(), 1);
    assert_eq!(&*unnamed[0].tags.title, "录音 04");
    let online = by_title(&state, "三").online.song().unwrap().clone();
    assert_eq!((online.id, online.by), (SongId(7), MatchedBy::File));

    let shown = &state.folders[0];
    assert_eq!((shown.id, shown.songs, shown.here), (folder, 4, true));
    assert!(shown.scanned_at.is_some() && shown.duration.as_secs() > 270);

    // The songs of one directory are one album, in its order.
    let albums = state.songs.albums();
    assert_eq!(albums[0].name, "".into());
    let songs = albums[1].songs.iter().map(|song| &*song.tags.title);
    assert_eq!(songs.collect::<Vec<_>>(), ["二", "一"]);
    let artists = state.songs.artists();
    let counts: Vec<_> = artists.iter().map(|a| (&*a.name, a.songs.len())).collect();
    assert_eq!(counts, [("", 1), ("乙", 1), ("歌手", 3)]);
    assert_eq!(
        artists[1].page,
        Some(Origin::Artist(lapis_model::ArtistId(2)))
    );

    assert_eq!(find_groups(&artists, "手").len(), 1);

    // Short ones are only left out.
    let ids: Vec<_> = state.songs.all().iter().map(|song| song.id).collect();
    library.set_options(LibraryOptions {
        min_duration: Duration::ZERO,
        ..quiet()
    });
    library.until("the short song", |state| state.songs.all().len() == 5);

    // Files that did not change are not read again: this one would show.
    let meta = fs::metadata(&first).unwrap();
    let mut bytes = fs::read(&first).unwrap();
    let at = bytes.windows(2).position(|w| w == [0x00, 0x4E]).unwrap();
    bytes[at + 1] = 0x4F;
    fs::write(&first, bytes).unwrap();
    let file = fs::File::options().write(true).open(&first).unwrap();
    file.set_modified(meta.modified().unwrap()).unwrap();
    drop(file);
    let state = home.open(quiet()).settled();
    assert_eq!(titles(&state), ["一", "三", "二", "录音 04"]);
    let after: Vec<_> = state.songs.all().iter().map(|song| song.id).collect();
    assert_eq!(after, ids);
}

#[test]
fn a_file_without_names_is_where_its_song_belongs() {
    let mut home = Home::new();
    home.put("录音 1.flac", &testing::flac(100));
    home.put("录音 2.flac", &testing::flac(100));
    let music = home.music();
    let library = home.open(quiet());
    block_on(library.add_folder(&music)).unwrap();
    let state = library.settled();
    assert!(state.songs.albums()[0].name.is_empty());
    let online = Online::Song(OnlineSong::new(&song(5, "x"), MatchedBy::User));
    library.set_online(vec![(state.songs.all()[0].id, online)]);
    let state = library.until("the album", |state| state.songs.albums().len() == 2);
    let albums = state.songs.albums();
    let named = albums.iter().find(|album| !album.name.is_empty()).unwrap();
    assert_eq!(
        (&*named.name, &*named.artist, named.songs.len()),
        ("专辑", "歌手", 1)
    );
    assert_eq!(named.page, Some(Origin::Album(AlbumId(30))));
    let artists = state.songs.artists();
    assert!(artists.iter().any(|artist| &*artist.name == "歌手"));
}

#[test]
fn changes_show_after_a_scan() {
    let mut home = Home::new();
    let path = home.put_song("a.mp3", &named("旧"));
    let other = home.put_song("b.mp3", &named("乙"));
    let music = home.music();
    home.open(quiet());
    let library = home.library.as_ref().unwrap();
    block_on(library.add_folder(&music)).unwrap();
    let state = library.settled();
    let id = by_title(&state, "旧").id;
    let online = |id| Online::Song(OnlineSong::new(&song(id, "x"), MatchedBy::User));
    library.set_online(vec![
        (id, online(5)),
        (by_title(&state, "乙").id, online(6)),
    ]);

    // Only the album: it is still the same song.
    let later = SystemTime::now() + Duration::from_secs(10);
    let touch = |path: &Path| {
        let file = fs::File::options().write(true).open(path).unwrap();
        file.set_modified(later).unwrap();
    };
    home.put_song(
        "a.mp3",
        &NewTags {
            album: "新专辑",
            ..named("旧")
        },
    );
    touch(&path);
    let song = by_title(&library.scanned(), "旧");
    assert_eq!((song.id, &*song.tags.album), (id, "新专辑"));
    assert_eq!(song.online, online(5));

    // Another song in the same file.
    home.put_song("a.mp3", &named("新"));
    let song = by_title(&library.scanned(), "新");
    assert_eq!((song.id, song.online.clone()), (id, Online::Unknown));

    // Gone, and back again.
    let away = home.dir.path().join("away.mp3");
    fs::rename(&other, &away).unwrap();
    let state = library.scanned();
    assert_eq!(by_title(&state, "乙").state, FileState::Missing);
    assert_eq!(state.songs.missing().len(), 1);
    fs::rename(&away, &other).unwrap();
    assert_eq!(by_title(&library.scanned(), "乙").state, FileState::Here);

    // Renamed and moved: what is known stays.
    let id = by_title(&library.state(), "乙").id;
    let moved = music.join("deeper/c.mp3");
    fs::create_dir(music.join("deeper")).unwrap();
    fs::rename(&other, &moved).unwrap();
    let state = library.scanned();
    let song = by_title(&state, "乙");
    assert_eq!((song.id, &*song.path), (id, &*moved));
    assert_eq!(
        (state.songs.all().len(), song.online.clone()),
        (2, online(6))
    );

    // Out of the folder: only the user can tell where.
    fs::rename(&moved, &away).unwrap();
    library.scanned();
    block_on(library.relocate(id, &away)).unwrap();
    let song = by_title(&library.scanned(), "乙");
    assert_eq!((song.id, song.state), (id, FileState::Here));
}

#[test]
fn a_folder_that_is_away_comes_back_with_its_songs() {
    let mut home = Home::new();
    home.put_song("a.mp3", &named("甲"));
    home.put("bad.mp3", b"nothing");
    let (music, away) = (home.music(), home.dir.path().join("away"));
    let library = home.open(quiet());
    let folder = block_on(library.add_folder(&music)).unwrap();
    let id = library.settled().songs.all()[0].id;

    fs::rename(&music, &away).unwrap();
    let state = library.scanned();
    assert!(state.songs.all().is_empty() && state.songs.missing().is_empty());
    assert_eq!((state.folders[0].here, state.folders[0].songs), (false, 1));
    assert_eq!(state.songs.away().len(), 1);
    fs::rename(&away, &music).unwrap();
    let state = library.scanned();
    assert_eq!((state.folders[0].here, state.songs.all()[0].id), (true, id));

    library.remove_folder(folder);
    let state = library.settled();
    assert!(state.folders.is_empty() && state.songs.all().is_empty());
    block_on(library.restore_folder(folder)).unwrap();
    assert_eq!(library.settled().songs.all()[0].id, id);

    // After a restart that is no longer possible.
    library.remove_folder(folder);
    library.settled();
    let library = home.open(quiet());
    assert!(library.settled().folders.is_empty());
    assert!(block_on(library.restore_folder(folder)).is_err());
}

#[test]
fn folders_are_known_as_long_as_one_of_the_two_files_is() {
    let mut home = Home::new();
    home.put_song("a.mp3", &named("甲"));
    let music = home.music();
    let library = home.open(quiet());
    block_on(library.add_folder(&music)).unwrap();
    let id = library.settled().songs.all()[0].id;
    home.library = None;
    let (settings, records) = ("settings.toml", "test.db");
    let written = fs::read_to_string(home.dir.path().join(settings)).unwrap();

    // The settings are damaged, and nothing in them can be read.
    fs::write(home.dir.path().join(settings), [0xFF, 0, 0xFF]).unwrap();
    assert_eq!(home.open(quiet()).settled().songs.all()[0].id, id);
    home.library = None;
    let again = Preferences::open(home.dir.path()).get();
    assert_eq!(again.library.folders, [music]);

    // They are not there for once: that is not worth all that is known.
    fs::remove_file(home.dir.path().join(settings)).unwrap();
    assert!(home.open(quiet()).settled().folders.is_empty());
    home.library = None;
    fs::write(home.dir.path().join(settings), &written).unwrap();
    assert_eq!(home.open(quiet()).settled().songs.all()[0].id, id);

    home.library = None;
    fs::write(home.dir.path().join(records), "not a database").unwrap();
    let state = home.open(quiet()).scanned();
    assert!(matches!(state.opened, Opened::Replaced(_)));
    assert_eq!(
        (state.folders.len(), titles(&state)),
        (1, vec!["甲".to_owned()])
    );
}

#[test]
fn folders_can_be_inside_each_other_and_places_left_out() {
    let mut home = Home::new();
    home.put_song("a.mp3", &named("甲"));
    home.put_song("inner/b.mp3", &named("乙"));
    home.put_song("downloads/c.mp3", &named("丙"));
    let music = home.music();
    let library = home.open(LibraryOptions {
        excluded: vec![music.join("downloads")],
        ..quiet()
    });
    let refused = block_on(library.add_folder(music.join("downloads"))).unwrap_err();
    assert_eq!(refused.kind, ErrorKind::Refused);
    let outer = block_on(library.add_folder(&music)).unwrap();
    let state = library.settled();
    assert_eq!(titles(&state), ["乙", "甲"]);
    let id = by_title(&state, "乙").id;

    let inner = block_on(library.add_folder(music.join("inner"))).unwrap();
    let state = library.settled();
    assert_eq!(state.songs.all().len(), 2);
    assert_eq!(by_title(&state, "乙").folder, inner);
    assert_eq!(state.songs.of_folder(outer).len(), 1);
    library.remove_folder(inner);
    let song = by_title(&library.settled(), "乙");
    assert_eq!((song.folder, song.id), (outer, id));

    library.set_options(quiet());
    assert_eq!(titles(&library.settled()), ["丙", "乙", "甲"]);
}

#[test]
fn some_files_of_an_excluded_place_can_be_there() {
    let mut home = Home::new();
    let music = home.music();
    home.put_song("a.mp3", &named("甲"));
    let loose = home.put_song("downloads/b.mp3", &named("乙"));
    let taken = home.put_song("downloads/c.mp3", &named("丙"));
    let elsewhere = home.put_song("old/d.mp3", &named("丁"));
    let options = |files: &[&PathBuf]| LibraryOptions {
        excluded: vec![music.join("downloads")],
        taken: vec![elsewhere.as_path().into()],
        loose: Some(Loose {
            folder: music.join("downloads"),
            files: files.iter().map(|path| path.as_path().into()).collect(),
        }),
        ..quiet()
    };
    let library = home.open(options(&[&loose]));
    let has =
        |titles_wanted: &'static [&str]| move |state: &LibraryState| titles(state) == titles_wanted;
    library.until("the loose one", has(&["乙"]));
    // Also when the folder around it is one of the library.
    block_on(library.add_folder(&music)).unwrap();
    let state = library.until("each of them once", has(&["乙", "甲"]));
    assert_eq!(state.folders.len(), 1);
    let counts = (state.folders[0].songs, state.loose.as_ref().unwrap().songs);
    assert_eq!(counts, (1, 1));
    let id = by_title(&state, "乙").id;
    library.scanned();

    let library = home.open(LibraryOptions {
        loose: None,
        ..options(&[])
    });
    // Nobody has looked yet.
    assert_eq!(titles(&library.scanned()), ["乙", "甲"]);
    library.set_options(options(&[&loose, &taken]));
    let state = library.until("one more", has(&["丙", "乙", "甲"]));
    assert_eq!(by_title(&state, "乙").id, id);
    library.set_options(options(&[&taken]));
    library.until("one less", has(&["丙", "甲"]));
    library.set_options(LibraryOptions {
        taken: Vec::new(),
        excluded: Vec::new(),
        ..options(&[])
    });
    library.until("all of them", has(&["丁", "丙", "乙", "甲"]));
}

#[test]
fn the_best_file_of_a_song_is_found_by_its_number() {
    let mut home = Home::new();
    let music = home.music();
    let note = note(7, "[]");
    let tags = NewTags {
        note: Some(&note),
        ..named("甲")
    };
    home.put_song("a.mp3", &tags);
    let bare = home.dir.path().join("bare");
    fs::write(&bare, testing::flac(61)).unwrap();
    let better = home.put("b.flac", b"");
    label(&bare, &better, &tags).unwrap();
    let library = home.open(quiet());
    block_on(library.add_folder(&music)).unwrap();
    let state = library.settled();
    let found = state.songs.of_online(SongId(7)).unwrap();
    assert_eq!((&*found.path, found.quality), (&*better, Quality::Lossless));
    assert!(state.songs.of_online(SongId(8)).is_none());
    fs::remove_file(better).unwrap();
    let state = library.scanned();
    assert!(
        state
            .songs
            .of_online(SongId(7))
            .unwrap()
            .path
            .ends_with("a.mp3")
    );
}

#[test]
fn changes_are_followed_as_they_happen() {
    let mut home = Home::new();
    let first = home.put_song("a.mp3", &named("甲"));
    let music = home.music();
    home.open(LibraryOptions::default());
    let library = home.library.as_ref().unwrap();
    block_on(library.add_folder(&music)).unwrap();
    let id = library.settled().songs.all()[0].id;

    let second = home.put_song("new/b.mp3", &named("乙"));
    let has = |title: &'static str| {
        move |state: &LibraryState| {
            let mut songs = state.songs.all().iter();
            songs.any(|song| &*song.tags.title == title && song.state == FileState::Here)
        }
    };
    library.until("the new song", has("乙"));
    home.put_song("a.mp3", &named("变了"));
    let state = library.until("the changed song", has("变了"));
    assert_eq!(by_title(&state, "变了").id, id);
    fs::rename(&first, music.join("z.mp3")).unwrap();
    library.until("the renamed song", |state| {
        let song = state.songs.get(id).unwrap();
        song.state == FileState::Here && song.path.ends_with("z.mp3")
    });
    // A whole directory, out and in again.
    let away = home.dir.path().join("away");
    fs::rename(second.parent().unwrap(), &away).unwrap();
    library.until("the missing song", |state| state.songs.missing().len() == 1);
    fs::rename(&away, second.parent().unwrap()).unwrap();
    library.until("the song that is back", has("乙"));
}

#[test]
fn a_sheet_takes_the_place_of_its_file() {
    let mut home = Home::new();
    home.put("disc.flac", &testing::flac(300));
    let sheet = "PERFORMER \"群星\"\nTITLE \"测试专辑\"\nFILE \"disc.flac\" WAVE\n\
        TRACK 01 AUDIO\nTITLE \"一\"\nINDEX 01 00:00:00\n\
        TRACK 02 AUDIO\nTITLE \"二\"\nPERFORMER \"乙\"\nINDEX 01 00:20:00\n";
    let path = home.put("disc.cue", sheet.as_bytes());
    let music = home.music();
    let library = home.open(quiet());
    block_on(library.add_folder(&music)).unwrap();
    let state = library.settled();
    // The first is short, but a part of an album.
    assert_eq!(titles(&state), ["一", "二"]);
    let song = by_title(&state, "二");
    assert_eq!(
        (song.duration.unwrap().as_secs(), &*song.artist()),
        (280, "乙")
    );
    assert_eq!(&*song.path, music.join("disc.flac"));
    let cue = song.cue.clone().unwrap();
    assert_eq!((cue.start.as_secs(), cue.end), (20, None));
    let whole = fs::metadata(&*song.path).unwrap().len();
    assert!(song.size > whole / 2 && song.size < whole);

    let sound = block_on(library.sound(song.id)).unwrap();
    assert_eq!(
        (sound.start.as_secs(), sound.end, sound.file.size()),
        (20, None, whole)
    );
    let same = song.song();
    assert_eq!((same.id, &*same.title), (SongId(0), "二"));
    assert_eq!(same.album.artwork, Artwork::File(song.id));

    // Taking one off the list does not touch the file.
    let kept = block_on(library.remove(vec![song.id], true)).unwrap();
    assert!(kept.is_empty() && song.path.exists());
    assert_eq!(titles(&library.scanned()), ["一"]);

    fs::remove_file(&*song.path).unwrap();
    let state = library.scanned();
    assert_eq!(by_title(&state, "一").state, FileState::Missing);
    fs::remove_file(path).unwrap();
    home.put("disc.flac", &testing::flac(300));
    let library = home.library.as_ref().unwrap();
    let state = library.scanned();
    assert_eq!(by_title(&state, "disc").state, FileState::Here);
}

const TWO_TRACKS: &str = "TITLE \"测试专辑\"\nFILE \"disc.flac\" WAVE\n\
    TRACK 01 AUDIO\nTITLE \"一\"\nINDEX 01 00:00:00\n\
    TRACK 02 AUDIO\nTITLE \"二\"\nINDEX 01 00:20:00\n";

/// Nobody else can read it meanwhile.
fn seize(path: &Path) -> fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    let mut options = fs::File::options();
    options.read(true).share_mode(0).open(path).unwrap()
}

#[test]
fn the_audio_of_a_sheet_can_come_later() {
    let mut home = Home::new();
    let music = home.music();
    home.open(LibraryOptions::default());
    let library = home.library.as_ref().unwrap();
    block_on(library.add_folder(&music)).unwrap();
    library.settled();
    home.put("disc.cue", TWO_TRACKS.as_bytes());
    // Read after the sheet, or along with it.
    home.put_song("a.mp3", &named("甲"));
    library.until("the other song", |state| titles(state) == ["甲"]);
    home.put("disc.flac", &testing::flac(300));
    library.until("the songs of the sheet", |state| {
        titles(state) == ["一", "二", "甲"]
    });

    // It is there, but somebody is still writing it.
    let audio = home.put("new/disc.flac", b"");
    let held = seize(&audio);
    home.put("new/disc.cue", TWO_TRACKS.as_bytes());
    home.put_song("new/b.mp3", &named("乙"));
    library.until("the next song", |state| {
        titles(state).contains(&"乙".into())
    });
    drop(held);
    fs::write(&audio, testing::flac(300)).unwrap();
    library.until("the songs of the second sheet", |state| {
        state.songs.all().len() == 6
    });
}

#[test]
fn a_sheet_keeps_its_songs_while_the_audio_cannot_be_read() {
    let mut home = Home::new();
    let audio = home.put("disc.flac", &testing::flac(300));
    home.put("disc.cue", TWO_TRACKS.as_bytes());
    let music = home.music();
    home.open(quiet());
    let library = home.library.as_ref().unwrap();
    block_on(library.add_folder(&music)).unwrap();
    let ids = |state: &LibraryState| -> Vec<FileId> {
        let songs = state.songs.all().iter();
        songs.map(|song| song.id).collect()
    };
    let before = ids(&library.settled());
    assert_eq!(before.len(), 2);
    let held = seize(&audio);
    home.put("disc.cue", format!("{TWO_TRACKS}\n").as_bytes());
    assert_eq!(ids(&library.scanned()), before);
    drop(held);
    assert_eq!(ids(&library.scanned()), before);
}

#[test]
fn songs_can_be_taken_off_the_list() {
    let mut home = Home::new();
    let path = home.put_song("a.mp3", &named("甲"));
    let music = home.music();
    let library = home.open(quiet());
    block_on(library.add_folder(&music)).unwrap();
    let id = library.settled().songs.all()[0].id;
    block_on(library.remove(vec![id], false)).unwrap();
    assert!(library.state().songs.all().is_empty() && path.exists());
    assert!(library.scanned().songs.all().is_empty());
    let library = home.open(quiet());
    assert!(library.settled().songs.all().is_empty());
    block_on(library.restore(vec![id])).unwrap();
    library.until("the song", |state| state.songs.get(id).is_some());

    // With the file, and back.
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

#[test]
fn the_service_knows_some_songs() {
    let mut home = Home::new();
    home.put_song("a.mp3", &named("甲"));
    home.put_song("b.mp3", &named("乙"));
    home.put_song("c.mp3", &named("丙"));
    let music = home.music();
    let library = home.open(quiet());
    block_on(library.add_folder(&music)).unwrap();
    let state = library.settled();
    library.set_online(vec![(by_title(&state, "丙").id, Online::Nothing)]);

    let service = Service::new();
    service.change(|shop| {
        shop.known.insert("甲".into(), song(1, "甲"));
        shop.known.insert("丙".into(), song(3, "丙"));
    });
    let catalog = Arc::new(service.clone());
    let known = library.identify(catalog.clone(), library.settled().songs.all());
    assert_eq!(block_on(known), Ok(1));
    let state = library.settled();
    let first = by_title(&state, "甲");
    assert_eq!(first.online.song().unwrap().id, SongId(1));
    let second = by_title(&state, "乙");
    assert_eq!((&second.online, second.asked), (&Online::Unknown, true));
    // What the user says stays.
    assert_eq!(by_title(&state, "丙").online, Online::Nothing);

    let library = home.open(quiet());
    let state = library.settled();
    assert_eq!(by_title(&state, "甲").online, first.online);
    assert_eq!(by_title(&state, "丙").online, Online::Nothing);
    service.change(|shop| shop.offline = true);
    let failed = block_on(library.identify(catalog, state.songs.all())).unwrap_err();
    assert_eq!(failed.kind, ErrorKind::Offline);
}

#[test]
fn the_service_is_left_alone_when_it_does_not_answer() {
    let mut home = Home::new();
    for n in 0..BATCH * 5 {
        home.put(&format!("{n}.flac"), &testing::flac(40));
    }
    let music = home.music();
    let library = home.open(quiet());
    block_on(library.add_folder(&music)).unwrap();
    let state = library.settled();
    let service = Service::new();
    let broken = || Error::new(ErrorKind::Server, "broken");
    // One failure is only about its own songs.
    service.change(|shop| {
        shop.fail_identify.push_back(broken());
        shop.known.insert("240".into(), song(1, "240"));
    });
    let known = library.identify(Arc::new(service.clone()), state.songs.all());
    assert_eq!(block_on(known), Ok(1));
    assert_eq!(service.change(|shop| shop.identified.len()), 5);
    service.change(|shop| {
        shop.identified.clear();
        shop.fail_identify.extend([broken(), broken(), broken()]);
    });
    let known = library.identify(Arc::new(service.clone()), state.songs.all());
    assert!(block_on(known).is_err());
    assert_eq!(service.change(|shop| shop.identified.len()), 3);
}

#[test]
fn a_new_database_gets_everything_again() {
    let mut home = Home::new();
    home.put_song("a.mp3", &named("甲"));
    let music = home.music();
    let library = home.open(quiet());
    block_on(library.add_folder(&music)).unwrap();
    let id = library.settled().songs.all()[0].id;
    library.set_online(vec![(id, Online::Nothing)]);
    let database = block_on(library.ask(|core| Ok(core.database().clone()))).unwrap();
    testing::damage(&database);
    drop(database);
    let library = home.open(quiet());
    let song = library.settled().songs.all()[0].clone();
    assert_eq!((song.id, &song.online), (id, &Online::Nothing));
}

#[test]
fn records_that_are_not_understood_stay() {
    let mut home = Home::new();
    home.put_song("a.mp3", &named("甲"));
    let music = home.music();
    let library = home.open(quiet());
    block_on(library.add_folder(&music)).unwrap();
    let id = library.settled().songs.all()[0].id.0 as i64;
    home.library = None;
    let file = home.dir.path().join("test.db");
    let record = |change: Option<&str>| {
        let database = Database::open(&file, [SCHEMA]);
        let change = change.map(str::to_owned);
        block_on(database.run(move |file| {
            if let Some(record) = change {
                let change = "UPDATE library_files SET record = ? WHERE id = ?";
                file.execute(change, (record, id))?;
            }
            let record = "SELECT record FROM library_files WHERE id = ?";
            file.query_row(record, [id], |row| row.get::<_, String>(0))
        }))
        .unwrap()
    };
    let known = record(None);
    // As a later version might write it.
    let later = known.replace("\"Unknown\"", "{\"Later\":1}");
    assert_ne!(later, known);
    record(Some(&later));
    // The file is read anew meanwhile.
    let state = home.open(quiet()).scanned();
    assert_eq!(titles(&state), ["甲"]);
    assert_ne!(state.songs.all()[0].id.0 as i64, id);
    home.library = None;
    assert_eq!(record(None), later);
    // It is there again once it is understood, and only once.
    record(Some(&known));
    let state = home.open(quiet()).settled();
    let ids: Vec<_> = state
        .songs
        .all()
        .iter()
        .map(|song| song.id.0 as i64)
        .collect();
    assert_eq!(ids, [id]);
}

#[test]
fn what_did_not_play_once_is_read_again() {
    // By how the tables were before.
    for (version, name, sound, format) in [
        (2, "a.ogg", "first.ogg", "ogg"),
        (3, "a.mp3", "he.m4a", "m4a"),
    ] {
        is_read_again(version, name, sound, format);
    }
}

fn is_read_again(version: u32, name: &str, sound: &str, format: &'static str) {
    let mut home = Home::new();
    let sounds = concat!(env!("CARGO_MANIFEST_DIR"), "/../lapis-audio/tests/audio");
    home.put(name, &fs::read(Path::new(sounds).join(sound)).unwrap());
    home.put_song("b.mp3", &named("乙"));
    let music = home.music();
    let options = || LibraryOptions {
        min_duration: Duration::ZERO,
        ..quiet()
    };
    let library = home.open(options());
    block_on(library.add_folder(&music)).unwrap();
    let songs = library.settled().songs.all().to_vec();
    assert_eq!(songs.len(), 2);
    home.library = None;

    // As it was written down before.
    let database = Database::open(home.dir.path().join("test.db"), [SCHEMA]);
    let changed = block_on(database.run(move |file| {
        file.execute(
            "UPDATE schema_versions SET version = ?1 WHERE name = 'library'",
            [version],
        )?;
        file.execute(
            "INSERT INTO library_files VALUES (999, 'not understood')",
            [],
        )?;
        file.execute(
            r#"UPDATE library_files
                SET record = replace(record, '"problem":null', '"problem":"unsupported"')
                WHERE id != 999 AND record ->> '$.content.Song.info.format' = ?1"#,
            [format],
        )
    }));
    assert_eq!(changed.unwrap(), 1);
    drop(database);

    let state = home.open(options()).scanned();
    assert!(state.songs.unplayable().is_empty());
    let ids = |songs: &[Arc<LocalSong>]| songs.iter().map(|song| song.id).collect::<Vec<_>>();
    assert_eq!(ids(state.songs.all()), ids(&songs));
}

#[test]
fn damaged_records_are_put_aside() {
    let mut home = Home::new();
    home.put_song("a.mp3", &named("甲"));
    let file = home.dir.path().join("test.db");
    fs::write(&file, [7; 5000]).unwrap();
    let music = home.music();
    let library = home.open(quiet());
    let state = library.settled();
    let Opened::Replaced(backup) = &state.opened else {
        panic!("{:?}", state.opened);
    };
    assert_eq!(fs::read(backup).unwrap(), [7; 5000]);
    block_on(library.add_folder(&music)).unwrap();
    library.settled();
    let library = home.open(quiet());
    assert_eq!(titles(&library.settled()), ["甲"]);
}

#[test]
fn a_scan_can_be_stopped() {
    let mut home = Home::new();
    for n in 0..300 {
        home.put(&format!("{n}.flac"), &testing::flac(40));
    }
    let music = home.music();
    let library = home.open(quiet());
    block_on(library.add_folder(&music)).unwrap();
    library.stop_scan();
    let state = library.settled();
    let found = state.songs.all().len();
    assert!(found < 300, "{found}");
    assert_eq!(state.folders[0].scanned_at, None);
    // What was not looked at is not missing, and the rest is found later.
    assert!(state.songs.missing().is_empty());
    assert_eq!(library.scanned().songs.all().len(), 300);
}

/// `cargo test --release -p lapis-files -- --ignored many --nocapture`
#[test]
#[ignore = "only tells how long things take"]
fn many_songs() {
    const COUNT: usize = 20_000;
    let mut home = Home::new();
    let bytes = testing::flac(40);
    for n in 0..COUNT {
        home.put(&format!("{}/{n}.flac", n / 12), &bytes);
    }
    let music = home.music();
    let time = |what: &str, start: Instant| println!("{what}: {:?}", start.elapsed());
    let library = home.open(quiet());
    let start = Instant::now();
    block_on(library.add_folder(&music)).unwrap();
    library.settled();
    time("first scan", start);
    let start = Instant::now();
    let library = home.open(quiet());
    let state = library.until("the songs", |state| state.loaded);
    time("start", start);
    library.settled();
    time("start and look for changes", start);
    assert_eq!(state.songs.all().len(), COUNT);
    let start = Instant::now();
    state.songs.albums();
    time("albums", start);
    let start = Instant::now();
    state.songs.artists();
    time("artists", start);
}
