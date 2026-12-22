//! One row: what it says about its song, and what a click on it does.

use std::ops::Range;
use std::sync::Arc;

use gpui::{
    App, ClickEvent, ElementId, Entity, FontWeight, HighlightStyle, SharedString, StyledText,
    Window,
};
use lapis_model::{ArtistId, Block, Playability, Quality, Song, Tag, Track};
use lapis_ui::format::{Calendar, clock, count, size};
use lapis_ui::{ActiveTheme, Badge, BadgeTone, IconName, Menu, MenuItem, TrackRow, motion};

use super::{Drawn, FADE, SongList, Start};
use crate::route::Route;
use crate::services::services;
use crate::song_actions;
use crate::songs::Known;
use crate::{artwork, navigator, words};

/// The id of a row, which stays with the song. Where rows come and go by
/// themselves the number of the entry does not.
pub(super) fn id(list: &SongList, entry: u32) -> ElementId {
    if list.spec.kind.is_none() {
        return ("track", entry as usize).into();
    }
    match list.entries[entry as usize].track {
        Track::Song(id) => ("song", id.0).into(),
        Track::Episode(id) => ("episode", id.0).into(),
        Track::File(id) => ("file", id.0).into(),
    }
}

pub(super) fn draw(
    list: &Entity<SongList>,
    at: usize,
    calendar: &Calendar,
    window: &mut Window,
    cx: &mut App,
) -> TrackRow {
    let this = list.read(cx);
    // The table may have been made before some rows went.
    let Some(&entry) = this.view.get(at) else {
        return TrackRow::loading(("row", at), at);
    };
    let given = this.entries[entry as usize].clone();
    let id = id(this, entry);
    let song = this.song(entry, cx).cloned();
    let scroll = this.scroll.clone();
    let selected = this.picked.contains(&entry);
    let ticked = this.is_picking.then_some(selected);
    let at_cursor = this.cursor.map_or(at == 0, |cursor| cursor == entry);
    let focused = at_cursor && this.focus.is_focused(window) && window.last_input_was_keyboard();
    let popped = (this.popped).and_then(|(popped, when)| (popped == entry).then_some(when));
    let gone = (this.leaving.as_ref())
        .filter(|leaving| leaving.entries.contains(&entry))
        .map(|leaving| leaving.since);

    let row = match &song {
        Some(song) => of_song(list, entry, at, song, window, cx).popped(popped),
        None => {
            let known = match given.track {
                Track::Song(id) => services(cx).songs.read(cx).get(id),
                Track::Episode(_) | Track::File(_) => None,
            };
            match known {
                Some(Known::Gone) => TrackRow::missing(id, at, "这首歌不在了"),
                Some(Known::Failed) => TrackRow::missing(id, at, "没能加载出来，点一下重试"),
                _ => TrackRow::loading(id, at),
            }
        }
    };
    let is_failed = song.is_none();
    let (click, press, menu) = (list.clone(), list.clone(), list.clone());
    let mut row = row
        .selected(selected)
        .ticked(ticked)
        .focused(focused)
        .lit_by(&scroll, window, cx)
        .on_click(move |event, _, cx| {
            click.update(cx, |list, cx| {
                list.clicked(entry, event, cx);
                if is_failed && list.known.failed > 0 {
                    list.retry(cx);
                }
            });
        })
        .on_press(move |event, _, cx| {
            press.update(cx, |list, cx| list.pressed(entry, event, cx));
        })
        .menu(move |_, cx| self::menu(&menu, entry, cx));
    let spec = &list.read(cx).spec;
    if let Some(at) = song.and_then(|song| song.released_at) {
        row = row.released(calendar.date(at));
    }
    if let Some(at) = given.at {
        row = row.added((spec.time)(calendar, at));
    }
    if let Some(plays) = given.plays {
        row = row.plays(count(plays.into()));
    }
    if let Some((plays, most)) = given.plays.zip(spec.most_plays) {
        let part = plays as f32 / most.max(1) as f32;
        row = row.times(format!("{plays} 次"), part);
    }
    if let Some(device) = given.device {
        row = row.device(words::device(device));
    }
    if let Some((line, hits)) = given.line {
        row = row.under(matched(line, hits, cx));
    }
    if let Some(file) = given.file {
        row = row.file(size(file.size), file.format);
    }
    if let Some(since) = gone {
        let part = motion::since(since, FADE, gpui_base::Easing::Linear, window, cx);
        row = row.leaving(part);
    }
    row
}

fn of_song(
    list: &Entity<SongList>,
    entry: u32,
    at: usize,
    song: &Arc<Song>,
    window: &mut Window,
    cx: &mut App,
) -> TrackRow {
    let this = list.read(cx);
    let given = &this.entries[entry as usize];
    let (track, number, kind) = (given.track, given.number, this.spec.kind.clone());
    let (is_free, hosts) = (this.spec.free, this.spec.hosts.clone());
    let id = id(this, entry);
    let cover = artwork::cover(
        &song.album.artwork,
        song.album.id.0,
        TrackRow::cover_size(this.spec.dense, cx),
        window,
        cx,
    );
    let mut row = TrackRow::new(id, at)
        .number(number)
        .cover(cover)
        .title(song.title.clone())
        .alias(song.subtitle.clone())
        .duration(clock(song.duration))
        .in_cloud(song.in_cloud);
    let album = song.album.id;
    row = if album.0 == 0 {
        row.album(song.album.name.clone())
    } else {
        row.album_link(song.album.name.clone(), move |_, cx| {
            navigator::go(Route::Album(album), cx);
        })
    };
    if kind.is_none() {
        row = match hosts {
            Some(hosts) => guests(row, song, &hosts),
            None => artists(row, song),
        };
        for (mark, tip) in marks(song, is_free) {
            row = row.mark(mark, tip);
        }
    }
    if let Playability::Blocked(why) = song.access.play {
        row = row.greyed(true).blocked(words::blocked(why));
    }

    let services = services(cx);
    let playback = services.playback.read(cx);
    if playback.track() == Some(track) {
        row = row.playing(playback.is_playing());
    }
    let play = list.clone();
    row = row.on_play(move |_, _, cx| play.update(cx, |list, cx| list.play(entry, cx)));
    let drawn = Drawn {
        list,
        entry,
        track,
        song,
    };
    if let Some(kind) = kind {
        return kind.dress(row, &drawn, cx);
    }

    let plays = song.access.play == Playability::Playable;
    if let Track::Song(id) = track {
        row = drawn.keep(drawn.heart(row, id, cx), id, cx);
        if plays {
            let song = song.clone();
            row = row.act(
                "download",
                IconName::Download,
                "下载",
                None,
                move |_, _, cx| song_actions::download(vec![song.clone()], cx),
            );
        }
    }
    row
}

/// A line of text in which what was looked for stands out.
fn matched(line: SharedString, hits: Vec<Range<usize>>, cx: &App) -> StyledText {
    let hit = HighlightStyle {
        color: Some(cx.theme().text),
        font_weight: Some(FontWeight::SEMIBOLD),
        ..HighlightStyle::default()
    };
    StyledText::new(line).with_highlights(hits.into_iter().map(|hit_at| (hit_at, hit)))
}

fn guests(row: TrackRow, song: &Song, hosts: &[ArtistId]) -> TrackRow {
    let guests = song.artists.iter().filter(|it| !hosts.contains(&it.id));
    guests.fold(row, |row, artist| {
        let id = artist.id;
        row.guest(artist.name.clone(), move |_, cx| {
            if id.0 != 0 {
                navigator::go(Route::Artist(id), cx);
            }
        })
    })
}

pub(super) fn artists(row: TrackRow, song: &Song) -> TrackRow {
    song.artists.iter().fold(row, |row, artist| {
        let (id, name) = (artist.id, artist.name.clone());
        // Names of files on this machine lead nowhere.
        if id.0 == 0 {
            row.artist_text(name)
        } else {
            row.artist(name, move |_, cx| navigator::go(Route::Artist(id), cx))
        }
    })
}

/// The menu of a row, or of everything that is picked if it is among that.
pub(super) fn menu(list: &Entity<SongList>, entry: u32, cx: &mut App) -> Menu {
    list.update(cx, |list, cx| {
        if !list.picked.contains(&entry) {
            list.pick_only(entry, cx);
        }
    });
    let this = list.read(cx);
    let picks = this.picks(cx);
    let source = this.spec.source.clone();
    let taking_out = this.spec.taking_out.clone();
    let kind = this.spec.kind.clone();
    let one = this.picked.len() == 1;
    let menu = if picks.is_empty() {
        Menu::new()
    } else {
        let play = list.clone();
        let play = move |cx: &mut App| {
            play.update(cx, |list, cx| {
                if one {
                    list.play(entry, cx);
                } else {
                    list.play_picks(cx);
                }
            });
        };
        match kind {
            Some(kind) => {
                let start: Start = std::rc::Rc::new(play);
                kind.menu(picks, start, cx)
            }
            None => song_actions::menu(picks, source, play, cx),
        }
        .separator()
    };
    let menu = match taking_out {
        Some(taking_out) => {
            let list = list.clone();
            let take = MenuItem::new(taking_out.label)
                .icon(taking_out.icon)
                .danger();
            let take = take.on_select(move |_, cx| list.update(cx, |list, cx| list.take_picks(cx)));
            menu.item(take).separator()
        }
        None => menu,
    };
    let list = list.clone();
    menu.item(
        MenuItem::new("多选")
            .icon(IconName::ListChecks)
            .on_select(move |_, cx| list.update(cx, |list, cx| list.start_picking(cx))),
    )
}

impl SongList {
    fn clicked(&mut self, entry: u32, event: &ClickEvent, cx: &mut gpui::Context<Self>) {
        let modifiers = event.modifiers();
        if modifiers.shift {
            self.pick_to(entry, cx);
        } else if self.is_picking || modifiers.secondary(cx) {
            self.toggle_pick(entry, cx);
        } else {
            self.pick_only(entry, cx);
            if event.click_count() == 2 {
                self.play(entry, cx);
            }
        }
    }

    /// Has everything that is picked leave the list.
    pub(super) fn take_picks(&mut self, cx: &mut gpui::Context<Self>) {
        let entries = self.picked.clone();
        self.take_out(entries, cx);
    }
}

/// What keeps a song from playing, in a word.
fn block(why: Block) -> &'static str {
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
fn marks(song: &Song, is_free: bool) -> impl Iterator<Item = (Badge, Option<SharedString>)> {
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
    let quality = match access.best {
        Some(Quality::Lossless) => Some("无损"),
        Some(Quality::HiRes) => Some("Hi-Res"),
        _ => None,
    };
    let quality = quality.map(|name| (line(name), Some(format!("最高音质：{name}").into())));
    [blocked, tag, exclusive, quality].into_iter().flatten()
}
