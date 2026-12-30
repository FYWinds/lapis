//! A single row: its content, click handling and context menu.

use std::sync::Arc;

use gpui::{App, ClickEvent, ElementId, Entity, SharedString, Window};
use lapis_model::{ArtistId, ArtistRef, Playability, Song, Track};
use lapis_ui::format::{Calendar, clock, count, size};
use lapis_ui::{
    Badge, Cell, IconName, LinkText, Menu, MenuItem, TrackColumn, TrackRow, Wording, motion,
};

use super::{Drawn, FADE, GIVE_WAY, SongList, Start, TAKE_PLACE};
use crate::data::artwork;
use crate::data::own_files::{blocked, on_disk};
use crate::data::scripts;
use crate::data::stock::Known;
use crate::playing::preview;
use crate::services::services;
use crate::text::{common, song_list as text};
use crate::things::song_actions;
use crate::things::song_marks;
use crate::things::song_marks::marks;
use crate::words;

/// The id of a row, which stays with the song. Lists with a `kind` can gain and
/// lose rows on their own, which changes entry indices, so they use track ids.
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
    // The table may have been built before some rows were removed.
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
    let exchange = (this.exchange.as_ref())
        .filter(|exchange| exchange.entry == entry)
        .map(|exchange| (exchange.since, exchange.is_new));
    let gone = (this.leaving.as_ref())
        .filter(|leaving| leaving.entries.contains(&entry))
        .map(|leaving| leaving.since);

    let row = match &song {
        Some(song) => of_song(list, entry, at, song, window, cx),
        None => {
            let known = match given.track {
                Track::Song(id) => services(cx).songs.read(cx).get(id),
                Track::Episode(_) | Track::File(_) => None,
            };
            match known {
                Some(Known::Gone) => TrackRow::missing(id, at, text::song_gone()),
                Some(Known::Failed) => TrackRow::missing(id, at, text::song_not_loaded()),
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
        row = row.cell(TrackColumn::Released, calendar.date(at));
    }
    if let Some(at) = given.at {
        let when = SharedString::from((spec.time)(calendar, at));
        row = row
            .cell(TrackColumn::Added, when.clone())
            .cell(TrackColumn::Played, when);
    }
    if let Some(plays) = given.plays {
        row = row.cell(TrackColumn::Plays, count(plays.into()));
    }
    if let Some((plays, most)) = given.plays.zip(spec.most_plays) {
        let part = plays as f32 / most.max(1) as f32;
        let times = Cell::Share(text::times(plays).into(), part);
        row = row.cell(TrackColumn::Times, times);
    }
    if let Some((icon, name)) = given.device.and_then(words::device) {
        row = row.cell(TrackColumn::Device, Cell::Sign(icon, name));
    }
    if let Some((line, hits)) = given.line {
        row = row.under(song_marks::marked(line, hits, cx));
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
    let file = given.file.clone();
    let id = id(this, entry);
    let names = scripts::song(song, cx);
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
        .title(Wording::new(song.title.clone(), names.title))
        .alias((song.subtitle.clone()).map(|alias| Wording::new(alias, names.alias)))
        .cell(
            TrackColumn::Album,
            song_marks::album(LinkText::new("album").script(names.album), &song.album),
        )
        .in_cloud(song.in_cloud);
    if !song.duration.is_zero() {
        row = row.cell(TrackColumn::Duration, clock(song.duration));
    }
    if let Some(file) = file {
        let mark = Cell::Mark(Badge::new(file.format), None);
        row = row
            .cell(TrackColumn::Size, size(file.size))
            .cell(TrackColumn::Format, mark);
    }
    if kind.is_none() {
        row = match hosts {
            Some(hosts) => {
                let guests = guests(song, &hosts).script(names.artists);
                row.cell(TrackColumn::Guests, guests)
            }
            None => row.artists(song_marks::artists(song, cx)),
        };
        for (mark, tip) in marks(song, is_free, cx) {
            row = row.mark(mark, tip);
        }
    }
    if let Some(why) = blocked(track, song, cx) {
        row = row.blocked(words::blocked(why));
    }

    if let Some(dress) = list.read(cx).spec.dress.clone() {
        row = dress(row, track, cx);
    }
    let playback = services(cx).playback.read(cx);
    if playback.track() == Some(track) {
        row = row.playing(playback.is_playing());
    }
    let play = list.clone();
    row = row.on_play(move |_, _, cx| {
        play.update(cx, |list, cx| {
            if !list.ignores_click {
                list.hold = None;
                list.play(entry, cx);
            }
        });
    });
    if preview::is_possible(track) {
        let hold = list.clone();
        row = row
            .previewing(list.read(cx).previews(entry))
            .on_hold(move |event, window, cx| {
                hold.update(cx, |list, cx| list.cover_pressed(entry, event, window, cx));
            });
    }
    let drawn = Drawn {
        list,
        entry,
        track,
        song,
    };
    if let Some(kind) = kind {
        return kind.dress(row, &drawn, cx);
    }

    if let Track::Song(id) = track {
        row = drawn.keep(drawn.heart(row, id, cx), id, cx);
        let file = on_disk(track, cx);
        row = row.on_disk(file);
        if file.is_none() && song.access.play == Playability::Playable {
            let song = song.clone();
            row = row.act(
                "download",
                IconName::Download,
                common::download(),
                None,
                move |_, _, cx| song_actions::download(vec![song.clone()], cx),
            );
        }
    }
    row
}

fn guests(song: &Song, hosts: &[ArtistId]) -> LinkText {
    let is_host = |artist: &&ArtistRef| artist.id.is_some_and(|id| hosts.contains(&id));
    let guests = song.artists.iter().filter(|artist| !is_host(artist));
    let guests: Vec<_> = guests.cloned().collect();
    song_marks::credits(LinkText::new("guests"), &guests)
}

/// The menu for a row, or for the whole selection if the row is part of it.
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
            let take = MenuItem::new(taking_out.label).icon(taking_out.icon);
            let take = if taking_out.is_harmless {
                take
            } else {
                take.danger()
            };
            let take = take.on_select(move |_, cx| list.update(cx, |list, cx| list.take_picks(cx)));
            menu.item(take).separator()
        }
        None => menu,
    };
    let list = list.clone();
    menu.item(
        MenuItem::new(common::select_many())
            .icon(IconName::ListChecks)
            .on_select(move |_, cx| list.update(cx, |list, cx| list.start_picking(cx))),
    )
}

impl SongList {
    fn clicked(&mut self, entry: u32, event: &ClickEvent, cx: &mut gpui::Context<Self>) {
        if self.ignores_click {
            return;
        }
        // Released before the pointer was tracked.
        self.hold = None;
        let modifiers = event.modifiers();
        self.is_steered = false;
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

    /// Removes the selected rows from the list.
    pub(super) fn take_picks(&mut self, cx: &mut gpui::Context<Self>) {
        let entries = self.picked.clone();
        self.take_out(entries, cx);
    }
}
