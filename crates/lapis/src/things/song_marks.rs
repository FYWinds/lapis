//! Artists, album and badges of a song, wherever songs are listed.

use std::ops::Range;
use std::sync::Arc;

use gpui::{App, Div, FontWeight, HighlightStyle, SharedString, StyledText, div, prelude::*};
use lapis_model::{AlbumRef, AlbumSummary, ArtistRef, Block, Quality, Song, Tag, Track};
use lapis_ui::{ActiveTheme, Badge, BadgeTone, LinkText, Scripted as _, Wording};

use crate::data::own_files::blocked;
use crate::data::scripts;
use crate::shell::navigator;
use crate::shell::route::Route;
use crate::text::{common, song_marks as text};
use crate::things::song_actions::copying;
use crate::words;

/// Adds a name that links to its page and can be copied from the context menu,
/// where `copy` is the label. Names from local files have no page.
fn name(line: LinkText, name: &Arc<str>, page: Option<Route>, copy: &'static str) -> LinkText {
    let line = match page {
        Some(page) => line.link(name.clone(), move |_, cx| navigator::go(page, cx)),
        None => line.text(name.clone()),
    };
    line.offering(copying(copy, name))
}

pub fn album(line: LinkText, album: &AlbumRef) -> LinkText {
    let page = album.id.map(Route::Album);
    name(line, &album.name, page, common::copy_album())
}

pub fn title(song: &Song, cx: &App) -> Wording {
    Wording::new(song.title.clone(), scripts::song(song, cx).title)
}

/// The artists of a song, each linked to their page.
pub fn artists(song: &Song, cx: &App) -> LinkText {
    let script = scripts::song(song, cx).artists;
    credits(LinkText::new("artists").script(script), &song.artists)
}

pub fn album_artists(album: &AlbumSummary, cx: &App) -> LinkText {
    let script = scripts::album(album, cx).artists;
    credits(LinkText::new("artists").script(script), &album.artists)
}

/// The artists of a song as plain text.
pub fn by(song: &Song, cx: &App) -> Wording {
    Wording::new(names(&song.artists), scripts::song(song, cx).artists)
}

/// Adds artists to `line`, each linked to their page.
pub fn credits(line: LinkText, artists: &[ArtistRef]) -> LinkText {
    artists.iter().enumerate().fold(line, |line, (at, artist)| {
        let line = if at > 0 { line.text(" / ") } else { line };
        let page = artist.id.map(Route::Artist);
        name(line, &artist.name, page, common::copy_artist())
    })
}

/// Artist names as plain text.
pub fn names(artists: &[ArtistRef]) -> SharedString {
    if let [one] = artists {
        return one.name.clone().into();
    }
    let names: Vec<&str> = artists.iter().map(|artist| &*artist.name).collect();
    names.join(" / ").into()
}

/// A line with the search matches highlighted.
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

/// A short reason why a song cannot be played.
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

/// The badges of a song, each with a tooltip: why it cannot be played, then its
/// price, then its quality. `is_free` leaves out anything about the price.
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

/// Same as [`marks`] without the quality, for rows with little space.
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
        // The price badge already says that.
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
