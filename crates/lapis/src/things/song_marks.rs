//! What is said about a song beside its name, wherever songs are listed.

use std::ops::Range;
use std::sync::Arc;

use gpui::{App, Div, FontWeight, HighlightStyle, SharedString, StyledText, div, prelude::*};
use lapis_model::{AlbumRef, AlbumSummary, ArtistRef, Block, Quality, Song, Tag, Track};
use lapis_ui::{ActiveTheme, Badge, BadgeTone, LinkText, Scripted as _, Wording};

use crate::data::own_files::blocked;
use crate::data::scripts;
use crate::shell::navigator;
use crate::shell::route::Route;
use crate::text::song_marks as text;
use crate::words;

/// A name, with the way to its page. Names of files on this machine lead
/// nowhere.
fn name(line: LinkText, name: &Arc<str>, page: Option<Route>) -> LinkText {
    match page {
        Some(page) => line.link(name.clone(), move |_, cx| navigator::go(page, cx)),
        None => line.text(name.clone()),
    }
}

pub fn album(line: LinkText, album: &AlbumRef) -> LinkText {
    name(line, &album.name, album.id.map(Route::Album))
}

pub fn title(song: &Song, cx: &App) -> Wording {
    Wording::new(song.title.clone(), scripts::song(song, cx).title)
}

/// Those of a song, each leading to their page.
pub fn artists(song: &Song, cx: &App) -> LinkText {
    let script = scripts::song(song, cx).artists;
    credits(LinkText::new("artists").script(script), &song.artists)
}

pub fn album_artists(album: &AlbumSummary, cx: &App) -> LinkText {
    let script = scripts::album(album, cx).artists;
    credits(LinkText::new("artists").script(script), &album.artists)
}

/// Those of a song in plain words.
pub fn by(song: &Song, cx: &App) -> Wording {
    Wording::new(names(&song.artists), scripts::song(song, cx).artists)
}

/// The artists, on a line of its own kind.
pub fn credits(line: LinkText, artists: &[ArtistRef]) -> LinkText {
    artists.iter().enumerate().fold(line, |line, (at, artist)| {
        let line = if at > 0 { line.text(" / ") } else { line };
        name(line, &artist.name, artist.id.map(Route::Artist))
    })
}

/// Artists in plain words.
pub fn names(artists: &[ArtistRef]) -> SharedString {
    if let [one] = artists {
        return one.name.clone().into();
    }
    let names: Vec<&str> = artists.iter().map(|artist| &*artist.name).collect();
    names.join(" / ").into()
}

/// A line in which what was looked for stands out.
pub fn marked(line: impl Into<Wording>, hits: Vec<Range<usize>>, cx: &App) -> Div {
    let line = line.into();
    let hit = HighlightStyle {
        color: Some(cx.theme().text),
        font_weight: Some(FontWeight::SEMIBOLD),
        ..HighlightStyle::default()
    };
    let text = StyledText::new(line.text().clone());
    let text = text.with_highlights(hits.into_iter().map(|at| (at, hit)));
    div().min_w_0().truncate().script(line.script()).child(text)
}

/// What keeps a song from playing, in a word.
pub fn block(why: Block) -> &'static str {
    match why {
        Block::NoCopyright => text::no_copyright(),
        Block::Region => text::other_region(),
        Block::Payment => text::to_buy(),
        Block::DownloadOnly => text::download_only(),
        Block::Unreleased => text::unreleased(),
        Block::Unsupported | Block::Unknown => text::unplayable(),
    }
}

/// What stops a song from playing first, then what it costs, then its quality,
/// each with a word about it. `is_free`: nothing about what it costs.
pub fn marks(
    song: &Song,
    is_free: bool,
    cx: &App,
) -> impl Iterator<Item = (Badge, Option<SharedString>)> + use<> {
    rights(song, is_free, cx).chain(quality(song))
}

fn quality(song: &Song) -> Option<(Badge, Option<SharedString>)> {
    let name = match song.access.best {
        Some(Quality::Lossless) => text::lossless(),
        Some(Quality::HiRes) => text::hi_res(),
        _ => return None,
    };
    let mark = Badge::new(name).tone(BadgeTone::Line);
    Some((mark, Some(text::best_quality(name).into())))
}

/// The same for rows with little room.
pub fn marks_without_quality(
    song: &Song,
    cx: &App,
) -> impl Iterator<Item = (Badge, Option<SharedString>)> + use<> {
    rights(song, false, cx)
}

fn rights(
    song: &Song,
    is_free: bool,
    cx: &App,
) -> impl Iterator<Item = (Badge, Option<SharedString>)> + use<> {
    let access = &song.access;
    let why = blocked(Track::Song(song.id), song, cx);
    let is_blocked = why.is_some();
    let blocked = match why {
        Some(Block::Payment) if is_free => None,
        // The mark of the price says that already.
        Some(Block::Payment) if access.tag == Some(Tag::Paid) => None,
        Some(why) => {
            let mark = Badge::new(block(why)).tone(BadgeTone::Neutral);
            Some((mark, Some(words::blocked(why).into())))
        }
        None => access.stand_in.map(|_| {
            let mark = Badge::new(text::same_recording()).tone(BadgeTone::Line);
            (mark, Some(text::same_recording_hint().into()))
        }),
    };
    let costs = |tag: &Tag| matches!(tag, Tag::Paid | Tag::Trial);
    let tag = access.tag.filter(|tag| !(is_free && costs(tag)));
    let tag = tag.and_then(|tag| {
        let (name, tone, tip) = match tag {
            Tag::Paid => (
                text::paid_album(),
                BadgeTone::Accent,
                text::paid_album_hint(),
            ),
            _ if is_blocked => return None,
            Tag::Vip => (text::member(), BadgeTone::Accent, text::member_hint()),
            Tag::Trial => (text::trial(), BadgeTone::Line, text::trial_hint()),
            Tag::LimitedFree => (
                text::limited_free(),
                BadgeTone::Line,
                text::limited_free_hint(),
            ),
        };
        Some((Badge::new(name).tone(tone), Some(tip.into())))
    });
    let line = |name: &'static str| Badge::new(name).tone(BadgeTone::Line);
    let exclusive = access
        .exclusive
        .then(|| (line(text::exclusive()), Some(text::exclusive_hint().into())));
    [blocked, tag, exclusive].into_iter().flatten()
}
