//! What is said about a song beside its name, wherever songs are listed.

use std::ops::Range;
use std::sync::Arc;

use gpui::{App, FontWeight, HighlightStyle, SharedString, StyledText};
use lapis_model::{AlbumRef, ArtistRef, Block, Playability, Quality, Song, Tag};
use lapis_ui::{ActiveTheme, Badge, BadgeTone, LinkText};

use crate::shell::navigator;
use crate::shell::route::Route;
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

pub fn artists(artists: &[ArtistRef]) -> LinkText {
    credits(LinkText::new("artists"), artists)
}

/// The artists, on a line of its own kind.
pub fn credits(line: LinkText, artists: &[ArtistRef]) -> LinkText {
    artists.iter().enumerate().fold(line, |line, (at, artist)| {
        let line = if at > 0 { line.text(" / ") } else { line };
        name(line, &artist.name, artist.id.map(Route::Artist))
    })
}

/// The same in plain words.
pub fn names(artists: &[ArtistRef]) -> SharedString {
    if let [one] = artists {
        return one.name.clone().into();
    }
    let names: Vec<&str> = artists.iter().map(|artist| &*artist.name).collect();
    names.join(" / ").into()
}

/// A line in which what was looked for stands out.
pub fn marked(line: impl Into<SharedString>, hits: Vec<Range<usize>>, cx: &App) -> StyledText {
    let hit = HighlightStyle {
        color: Some(cx.theme().text),
        font_weight: Some(FontWeight::SEMIBOLD),
        ..HighlightStyle::default()
    };
    StyledText::new(line).with_highlights(hits.into_iter().map(|at| (at, hit)))
}

/// What keeps a song from playing, in a word.
pub fn block(why: Block) -> &'static str {
    match why {
        Block::NoCopyright => "无版权",
        Block::Region => "地区限制",
        Block::Payment => "要购买",
        Block::DownloadOnly => "仅限下载",
        Block::Unreleased => "专辑未发行",
        Block::Unsupported | Block::Unknown => "不能播放",
    }
}

/// What stops a song from playing first, then what it costs, then its quality,
/// each with a word about it. `is_free`: nothing about what it costs.
pub fn marks(song: &Song, is_free: bool) -> impl Iterator<Item = (Badge, Option<SharedString>)> {
    rights(song, is_free).chain(quality(song))
}

fn quality(song: &Song) -> Option<(Badge, Option<SharedString>)> {
    let name = match song.access.best {
        Some(Quality::Lossless) => "无损",
        Some(Quality::HiRes) => "Hi-Res",
        _ => return None,
    };
    let mark = Badge::new(name).tone(BadgeTone::Line);
    Some((mark, Some(format!("最高音质：{name}").into())))
}

/// The same for rows with little room.
pub fn marks_without_quality(song: &Song) -> impl Iterator<Item = (Badge, Option<SharedString>)> {
    rights(song, false)
}

fn rights(song: &Song, is_free: bool) -> impl Iterator<Item = (Badge, Option<SharedString>)> {
    let access = &song.access;
    let blocked = match access.play {
        Playability::Blocked(Block::Payment) if is_free => None,
        // The mark of the price says that already.
        Playability::Blocked(Block::Payment) if access.tag == Some(Tag::Paid) => None,
        Playability::Blocked(why) => {
            let mark = Badge::new(block(why)).tone(BadgeTone::Neutral);
            Some((mark, Some(words::blocked(why).into())))
        }
        Playability::Playable => None,
    };
    let is_blocked = access.play != Playability::Playable;
    let costs = |tag: &Tag| matches!(tag, Tag::Paid | Tag::Trial);
    let tag = access.tag.filter(|tag| !(is_free && costs(tag)));
    let tag = tag.and_then(|tag| {
        let (name, tone, tip) = match tag {
            Tag::Paid => ("专辑付费", BadgeTone::Accent, "买了这张专辑才能听完整的歌"),
            _ if is_blocked => return None,
            Tag::Vip => ("VIP", BadgeTone::Accent, "会员歌曲"),
            Tag::Trial => ("试听", BadgeTone::Line, "不是会员时只能听一段"),
            Tag::LimitedFree => ("限免", BadgeTone::Line, "现在免费，过些时候就要会员"),
        };
        Some((Badge::new(name).tone(tone), Some(tip.into())))
    });
    let line = |name: &'static str| Badge::new(name).tone(BadgeTone::Line);
    let exclusive = access
        .exclusive
        .then(|| (line("独家"), Some("只有网易云音乐有".into())));
    [blocked, tag, exclusive].into_iter().flatten()
}
