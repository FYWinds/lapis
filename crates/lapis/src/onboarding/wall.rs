//! Covers of the music that is on this computer, one of each album: of the
//! user's own files, and of what was downloaded.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use blocking::unblock;
use gpui::{
    AnyElement, App, BoxShadow, Context, Effect, RenderImage, Task, Window, black, div, point,
    prelude::*, px, with_effect,
};
use lapis_files::{Downloaded, DownloadsState, Item, LibraryState, LocalSong};
use lapis_model::{Artwork, FileId};
use lapis_ui::{ActiveTheme, Cover, CoverArt, motion};

use super::Tour;
use crate::data::artwork;
use crate::services::services;

pub const CELLS: usize = 12;
/// So many albums are looked at when many of them have no picture.
const MOST: usize = 4 * CELLS;
/// How a cover comes, and how long after the one before it.
const POPS: Duration = Duration::from_millis(420);
const POPS_APART: Duration = Duration::from_millis(45);

/// Where a picture is looked for: in the file, and then where the service says
/// that it is.
#[derive(Debug, Clone, PartialEq)]
enum Whose {
    Own(FileId),
    Download(Arc<Path>),
}

/// Songs without a name for their album are each on one of their own.
#[derive(PartialEq)]
struct Album<'a> {
    name: &'a str,
    artist: &'a str,
}

struct Song<'a> {
    whose: Whose,
    album: Album<'a>,
    artwork: &'a Artwork,
}

impl<'a> Song<'a> {
    fn own(song: &'a LocalSong) -> Self {
        let tags = &song.tags;
        let artist = match &*tags.album_artist {
            "" => tags.artists.first().map_or("", |artist| artist),
            artist => artist,
        };
        Self {
            whose: Whose::Own(song.id),
            album: Album {
                name: &tags.album,
                artist,
            },
            artwork: match song.online.song() {
                Some(online) => &online.album.artwork,
                None => &Artwork::None,
            },
        }
    }

    fn downloaded(file: &'a Downloaded) -> Self {
        let (album, artwork) = match &*file.item {
            Item::Episode(episode) => {
                let podcast = &episode.podcast;
                let album = Album {
                    name: &podcast.title,
                    artist: "",
                };
                (album, &episode.artwork)
            }
            Item::Song(song) => (Album::of(song), &song.album.artwork),
            Item::Cloud(file) => (Album::of(&file.song), &file.song.album.artwork),
        };
        Self {
            whose: Whose::Download(file.path.clone()),
            album,
            artwork,
        }
    }
}

impl<'a> Album<'a> {
    fn of(song: &'a lapis_model::Song) -> Self {
        Self {
            name: &song.album.name,
            artist: song.artists.first().map_or("", |artist| &artist.name),
        }
    }
}

/// One song of each album, from the two kinds in turn.
fn choose<'a>(own: &'a LibraryState, downloads: &'a DownloadsState) -> Vec<Song<'a>> {
    fn add<'a>(songs: &mut impl Iterator<Item = Song<'a>>, chosen: &mut Vec<Song<'a>>) {
        let next = songs.find(|song| {
            song.album.name.is_empty() || chosen.iter().all(|it| it.album != song.album)
        });
        chosen.extend(next);
    }
    let mut own = own.songs.all().iter().map(|song| Song::own(song));
    let files = downloads.files().iter().filter(|file| !file.missing);
    let mut downloads = files.map(|file| Song::downloaded(file));
    let mut chosen: Vec<Song> = Vec::new();
    loop {
        let before = chosen.len();
        add(&mut own, &mut chosen);
        add(&mut downloads, &mut chosen);
        if chosen.len() == before || chosen.len() >= MOST {
            return chosen;
        }
    }
}

enum Looked {
    Not,
    Looking {
        _reading: Task<()>,
    },
    Found(Arc<RenderImage>),
    /// It has no picture, or that cannot be had.
    Without,
}

/// When a cover came to its place.
enum Came {
    /// It was there from the start.
    Before,
    /// It is not loaded yet.
    Not,
    At(Instant),
}

struct Piece {
    whose: Whose,
    artwork: Artwork,
    looked: Looked,
    came: Came,
}

/// They take room on the graphics card until they are given up.
fn drop_pictures(pieces: Vec<Piece>, cx: &mut App) {
    for piece in pieces {
        if let Looked::Found(picture) = piece.looked {
            cx.drop_image(picture, None);
        }
    }
}

pub struct Wall {
    /// In the order they are shown in.
    pieces: Vec<Piece>,
}

impl Wall {
    pub fn new(cx: &App) -> Self {
        let mut wall = Self { pieces: Vec::new() };
        wall.add(|| Came::Before, cx);
        wall
    }

    fn add(&mut self, came: impl Fn() -> Came, cx: &App) {
        let engine = &services(cx).engine;
        let (own, downloads) = (engine.local().state(), engine.downloads().state());
        for song in choose(&own, &downloads) {
            if self.pieces.len() >= MOST {
                break;
            }
            if self.pieces.iter().all(|piece| piece.whose != song.whose) {
                self.pieces.push(Piece {
                    whose: song.whose,
                    artwork: song.artwork.clone(),
                    looked: Looked::Not,
                    came: came(),
                });
            }
        }
    }

    /// There is other music than before. What is shown stays for as long as it
    /// is there.
    pub fn follow(&mut self, cx: &mut App) {
        let engine = &services(cx).engine;
        let (own, downloads) = (engine.local().state(), engine.downloads().state());
        let is_there = |whose: &Whose| match whose {
            Whose::Own(id) => {
                let songs = own.songs.all();
                songs.binary_search_by_key(id, |song| song.id).is_ok()
            }
            Whose::Download(path) => {
                let mut files = downloads.files().iter();
                files.any(|file| !file.missing && file.path == *path)
            }
        };
        let gone = self.pieces.extract_if(.., |piece| !is_there(&piece.whose));
        let gone: Vec<Piece> = gone.collect();
        drop_pictures(gone, cx);
        self.add(|| Came::Not, cx);
    }

    pub fn let_go(&mut self, cx: &mut App) {
        drop_pictures(std::mem::take(&mut self.pieces), cx);
    }

    /// Looks for as many pictures as there are places left for.
    fn look(&mut self, pixels: u32, cx: &mut Context<Tour>) {
        let is_used =
            |piece: &&Piece| matches!(piece.looked, Looked::Looking { .. } | Looked::Found(_));
        let left = CELLS.saturating_sub(self.pieces.iter().filter(is_used).count());
        let next = self.pieces.iter_mut();
        let next = next.filter(|piece| matches!(piece.looked, Looked::Not));
        for piece in next.take(left) {
            let whose = piece.whose.clone();
            let picture = picture(&whose, piece.artwork.clone(), pixels, cx);
            let reading = cx.spawn(async move |this, cx| {
                let picture = picture.await;
                let _ = this.update(cx, |this, cx| {
                    this.folders.wall.found(&whose, picture);
                    cx.notify();
                });
            });
            piece.looked = Looked::Looking { _reading: reading };
        }
    }

    fn found(&mut self, whose: &Whose, picture: Option<Arc<RenderImage>>) {
        let Some(piece) = self.pieces.iter_mut().find(|piece| piece.whose == *whose) else {
            return;
        };
        let looked = picture.map_or(Looked::Without, Looked::Found);
        // This is the end of that task, which must not be dropped while it runs.
        if let Looked::Looking { _reading } = std::mem::replace(&mut piece.looked, looked) {
            _reading.detach();
        }
    }

    /// Those that show already, in their order. A place that one is still to
    /// come to is `None`. `pixels` is how wide they are at most.
    pub fn draw(
        &mut self,
        side: f32,
        pixels: u32,
        window: &mut Window,
        cx: &mut Context<Tour>,
    ) -> Vec<Option<AnyElement>> {
        self.look(pixels, cx);
        let mut last: Option<Instant> = None;
        let mut covers = Vec::with_capacity(CELLS);
        for piece in &mut self.pieces {
            // They come in their order, whichever is loaded first.
            let picture = match &piece.looked {
                Looked::Without => continue,
                Looked::Not | Looked::Looking { .. } => break,
                Looked::Found(picture) => picture.clone(),
            };
            if let Came::Not = piece.came {
                let next = last.map(|last| last + motion::paced(POPS_APART));
                let now = Instant::now();
                piece.came = Came::At(next.map_or(now, |next| next.max(now)));
            }
            let since = match piece.came {
                Came::At(since) => Some(since),
                Came::Before | Came::Not => None,
            };
            last = since.or(last);
            covers.push(cover(picture, side, since, window, cx));
        }
        covers
    }
}

fn cover(
    picture: Arc<RenderImage>,
    side: f32,
    since: Option<Instant>,
    window: &mut Window,
    cx: &App,
) -> Option<AnyElement> {
    // Until then the place is an empty one.
    if since.is_some_and(|since| since > Instant::now()) {
        window.request_animation_frame();
        return None;
    }
    let radius = cx.theme().radius_lg;
    let art = CoverArt::Picture {
        of: picture.id.0 as u64,
        image: picture,
    };
    let cover = div()
        .size_full()
        .rounded(radius)
        .shadow(vec![BoxShadow {
            color: black().opacity(0.5),
            offset: point(px(0.), px(10.)),
            blur_radius: px(12.),
            spread_radius: px(-8.),
            inset: false,
        }])
        .child(Cover::new(art, px(side)).radius(radius));
    let come = since.map_or(1., |since| {
        motion::since(since, POPS, motion::EMPHASIZED_OUT, window, cx)
    });
    Some(if come < 1. {
        let effect = Effect::new().opacity(come).scale(0.7 + 0.3 * come);
        with_effect(cover, effect).into_any_element()
    } else {
        cover.into_any_element()
    })
}

fn picture(
    whose: &Whose,
    artwork: Artwork,
    pixels: u32,
    cx: &App,
) -> Task<Option<Arc<RenderImage>>> {
    let engine = &services(cx).engine;
    let pictures = engine.pictures().clone();
    let inside = match whose {
        Whose::Own(id) => {
            let cover = engine.local().cover(*id);
            cx.background_spawn(async move { cover.await.ok().flatten() })
        }
        Whose::Download(path) => {
            let path = path.clone();
            let cover = unblock(move || lapis_files::cover(&path).ok().flatten());
            cx.background_spawn(cover)
        }
    };
    cx.background_spawn(async move {
        let inside = inside.await;
        if let Some(file) = inside
            && let Some(picture) = artwork::picture(&file, pixels).await
        {
            return Some(picture);
        }
        let Artwork::Remote(address) = artwork else {
            return None;
        };
        artwork::picture(&pictures.get(&address, pixels).await.ok()?, pixels).await
    })
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use gpui::{Entity, TestAppContext};
    use image::{ImageFormat, Rgb, RgbImage};
    use lapis_files::{DownloadSettings, Note, NoteKind};

    use super::*;
    use crate::made_up;

    /// A song as others would have written it: silence with these words in it,
    /// and long enough to be music.
    struct File {
        name: String,
        album: String,
        has_picture: bool,
        /// What says which song of the service it is.
        note: Option<String>,
    }

    fn frame(kind: &[u8; 4], content: &[u8]) -> Vec<u8> {
        let size = u32::try_from(content.len()).expect("it is small");
        [kind.as_slice(), &size.to_be_bytes(), &[0, 0], content].concat()
    }

    impl File {
        fn new(name: impl Into<String>, album: impl Into<String>, has_picture: bool) -> Self {
            Self {
                name: name.into(),
                album: album.into(),
                has_picture,
                note: None,
            }
        }

        fn noted(self, id: u64, picture: &str) -> Self {
            let Self { name, album, .. } = &self;
            let json = format!(
                r#"{{"musicId":{id},"musicName":"{name}","artist":[["Somebody",1]],"albumId":{id},"album":"{album}","albumPic":"{picture}","duration":1000}}"#
            );
            let note = Note {
                kind: NoteKind::Song,
                json,
            };
            Self {
                note: Some(note.text()),
                ..self
            }
        }

        fn write(&self, folder: &Path) {
            let text = |kind, text: &str| frame(kind, &[b"\0", text.as_bytes()].concat());
            let mut tag = [
                text(b"TIT2", &self.name),
                text(b"TPE1", "Somebody"),
                text(b"TALB", &self.album),
            ]
            .concat();
            if let Some(note) = &self.note {
                tag.extend(frame(b"COMM", &[b"\0eng\0", note.as_bytes()].concat()));
            }
            if self.has_picture {
                let mut picture = std::io::Cursor::new(Vec::new());
                RgbImage::from_pixel(8, 8, Rgb([200, 40, 40]))
                    .write_to(&mut picture, ImageFormat::Png)
                    .expect("it is written to memory");
                let head = b"\0image/png\0\x03\0";
                tag.extend(frame(b"APIC", &[head, &**picture.get_ref()].concat()));
            }
            let size = tag.len();
            let size = [21, 14, 7, 0].map(|by| (size >> by & 0x7f) as u8);
            let mut sound = vec![0; 417];
            sound[..4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x64]);
            let file = [b"ID3\x03\0\0".as_slice(), &size, &tag, &sound.repeat(1600)].concat();
            fs::write(folder.join(&self.name).with_extension("mp3"), file)
                .expect("the folder can be written to");
        }
    }

    fn write(folder: PathBuf, files: impl IntoIterator<Item = File>) -> PathBuf {
        fs::create_dir_all(&folder).expect("there is a place for files");
        files.into_iter().for_each(|file| file.write(&folder));
        folder
    }

    /// The names of the files with a cover, once everything was looked at that
    /// is to be.
    fn shown(tour: &Entity<Tour>, count: usize, cx: &mut TestAppContext) -> Vec<String> {
        let seen = tour.clone();
        made_up::until(cx, "the music", |cx| {
            seen.read(cx).folders.wall.pieces.len() == count
        });
        loop {
            tour.update(cx, |tour, cx| tour.folders.wall.look(16, cx));
            let is_looking = |piece: &Piece| matches!(piece.looked, Looked::Looking { .. });
            if !cx.read(|cx| (seen.read(cx).folders.wall.pieces.iter()).any(is_looking)) {
                break;
            }
            made_up::until(cx, "the pictures", |cx| {
                !(seen.read(cx).folders.wall.pieces.iter()).any(is_looking)
            });
        }
        cx.read(|cx| {
            let own = services(cx).engine.local().state();
            let pieces = seen.read(cx).folders.wall.pieces.iter();
            let found = pieces.filter(|piece| matches!(piece.looked, Looked::Found(_)));
            let paths = found.map(|piece| match &piece.whose {
                Whose::Own(id) => own.songs.get(*id).expect("it is there").path.clone(),
                Whose::Download(path) => path.clone(),
            });
            let names = paths.map(|path| path.file_stem().map(|it| it.to_string_lossy().into()));
            names.flatten().collect()
        })
    }

    fn start(cx: &mut TestAppContext) -> (made_up::World, Entity<Tour>, PathBuf) {
        let world = made_up::start(cx);
        let dir = cx.read(|cx| services(cx).engine.dir().to_path_buf());
        let window = cx.add_empty_window();
        let tour = window.update(|window, cx| cx.new(|cx| Tour::new(false, window, cx)));
        (world, tour, dir)
    }

    #[gpui::test]
    fn covers_are_of_own_files_and_downloads_in_turn(cx: &mut TestAppContext) {
        let (_world, tour, dir) = start(cx);
        let music = write(
            dir.join("music"),
            [
                File::new("own", "One", true),
                File::new("own 2", "One", true),
                File::new("bare", "Bare", false),
            ],
        );
        let downloads = write(
            dir.join("others"),
            [
                File::new("inside", "Two", true).noted(7001, "nowhere"),
                File::new("online", "Three", false).noted(7002, "made-up:3"),
                File::new("neither", "Four", false).noted(7003, "nowhere"),
                File::new("nobody's", "Five", true),
            ],
        );
        cx.update(|cx| {
            let engine = &services(cx).engine;
            // What is in another folder is looked at now.
            engine
                .downloads()
                .set_settings(DownloadSettings::new(downloads));
            drop(engine.local().add_folder(music));
        });
        let shown = shown(&tour, 6, cx);
        let mut names: Vec<&str> = shown
            .iter()
            .map(|name| name.trim_end_matches(" 2"))
            .collect();
        names.sort_unstable();
        assert_eq!(names, ["inside", "nobody's", "online", "own"]);
    }

    #[gpui::test]
    fn albums_without_a_picture_make_room_for_others(cx: &mut TestAppContext) {
        let (_world, tour, dir) = start(cx);
        let files = (0..30).map(|at| {
            let name = format!("{at:02}");
            File::new(&name, &name, at % 2 == 0)
        });
        let music = write(dir.join("music"), files);
        cx.update(|cx| drop(services(cx).engine.local().add_folder(music)));
        let shown = shown(&tour, 30, cx);
        assert_eq!(shown.len(), CELLS);
        // Nothing was looked at in vain once the wall was full.
        let is_left = |piece: &Piece| matches!(piece.looked, Looked::Not);
        let left = cx.read(|cx| {
            let pieces = tour.read(cx).folders.wall.pieces.iter();
            pieces.filter(|piece| is_left(piece)).count()
        });
        assert!(left > 0);
    }
}
