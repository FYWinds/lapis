//! One row: what it says about its song, and what a click on it does.

use std::ops::Range;
use std::sync::Arc;

use gpui::{
    App, ClickEvent, ElementId, Entity, FontWeight, HighlightStyle, SharedString, StyledText,
    Window,
};
use lapis_model::{ArtistId, ArtistRef, Playability, Song, Track};
use lapis_ui::format::{Calendar, clock, count, size};
use lapis_ui::{ActiveTheme, IconName, Menu, MenuItem, TrackRow, motion};

use super::{Drawn, FADE, GIVE_WAY, SongList, Start, TAKE_PLACE};
use crate::route::Route;
use crate::services::services;
use crate::song_actions;
use crate::song_marks::marks;
use crate::stock::Known;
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
    let exchange = (this.exchange.as_ref())
        .filter(|exchange| exchange.entry == entry)
        .map(|exchange| (exchange.since, exchange.is_new));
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
    if let Some((since, is_new)) = exchange {
        row = row.coming(if is_new {
            motion::since(since, TAKE_PLACE, motion::EMPHASIZED_OUT, window, cx)
        } else {
            1. - motion::since(since, GIVE_WAY, gpui_base::Easing::Linear, window, cx)
        });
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
        artwork::seed(&song.album),
        TrackRow::cover_size(this.spec.dense, cx),
        window,
        cx,
    );
    let mut row = TrackRow::new(id, at)
        .number(number)
        .cover(cover)
        .title(song.title.clone())
        .alias(song.subtitle.clone())
        .duration(if song.duration.is_zero() {
            String::new()
        } else {
            clock(song.duration)
        })
        .in_cloud(song.in_cloud);
    let album = song.album.name.clone();
    row = match song.album.id {
        Some(id) => row.album_link(album, move |_, cx| navigator::go(Route::Album(id), cx)),
        None => row.album(album),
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

    if let Some(dress) = list.read(cx).spec.dress.clone() {
        row = dress(row, track, cx);
    }
    let playback = services(cx).playback.read(cx);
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
    let is_host = |artist: &&ArtistRef| artist.id.is_some_and(|id| hosts.contains(&id));
    let guests = song.artists.iter().filter(|artist| !is_host(artist));
    guests.fold(row, |row, artist| {
        let id = artist.id;
        row.guest(artist.name.clone(), move |_, cx| {
            if let Some(id) = id {
                navigator::go(Route::Artist(id), cx);
            }
        })
    })
}

/// Names of files on this machine lead nowhere.
pub(super) fn artists(row: TrackRow, song: &Song) -> TrackRow {
    song.artists.iter().fold(row, |row, artist| {
        let name = artist.name.clone();
        match artist.id {
            Some(id) => row.artist(name, move |_, cx| navigator::go(Route::Artist(id), cx)),
            None => row.artist_text(name),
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
    let (kind, also) = (this.spec.kind.clone(), this.spec.also.clone());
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
    let also = also.and_then(|also| also(&list.read(cx).picks(cx), cx));
    let menu = match also {
        Some(also) => menu.item(also).separator(),
        None => menu,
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
