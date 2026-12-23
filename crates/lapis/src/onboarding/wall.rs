//! Covers of the music on this computer, one per album, from both the user's
//! own files and the downloads.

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
/// Maximum number of albums to try when many of them have no cover.
const MOST: usize = 4 * CELLS;
/// Duration of a cover's entrance, and the delay between two covers.
const POPS: Duration = Duration::from_millis(420);
const POPS_APART: Duration = Duration::from_millis(45);

/// The file to read a cover from. If it has none, the cover is loaded from the
/// service.
#[derive(Debug, Clone, PartialEq)]
enum Whose {
    Own(FileId),
    Download(Arc<Path>),
}

/// Songs without an album name each count as an album of their own.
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

/// Picks one song per album, alternating between own files and downloads.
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
    /// There is no cover, or it couldn't be loaded.
    Without,
}

/// When a cover appeared.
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

/// Frees the pictures, which stay in GPU memory until they are dropped.
fn drop_pictures(pieces: Vec<Piece>, cx: &mut App) {
    for piece in pieces {
        if let Looked::Found(picture) = piece.looked {
            cx.drop_image(picture, None);
        }
    }
}

pub struct Wall {
    /// In display order.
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

    /// Updates the covers after the music changed. Covers on screen stay as
    /// long as their file exists.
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

    /// Starts loading as many covers as there are free cells.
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
        // `_reading` is the task that called this, so it must not be dropped
        // while it runs.
        if let Looked::Looking { _reading } = std::mem::replace(&mut piece.looked, looked) {
            _reading.detach();
        }
    }

    /// The covers loaded so far, in order. `None` is a cell whose cover hasn't
    /// appeared yet. `pixels` is the maximum width of the pictures.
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
            // Covers appear in order, no matter which one loads first.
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
    // The cell stays empty until then.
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
