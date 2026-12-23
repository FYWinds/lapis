//! Rows for local music.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, SharedString};
use lapis_files::{FileState, Format, LocalSong, Problem};
use lapis_model::{FileId, FolderId, Track};
use lapis_player::queue::Source;
use lapis_ui::format::{clock, size};
use lapis_ui::{Badge, Cell, IconName, Menu, Toast, TrackColumn, TrackRow, toast};

use super::super::dialogs::{self, Facts, Removal};
use super::super::shelf::{format_name, shelf};
use super::super::{choose_paths, matching, name_of, shown};
use super::{
    Off, bitrate, day, first_items, icon_item, named, no_match, sealed_note, upgrade_item,
};
use crate::app::outside::{Wanted, reveal};
use crate::dialogs::{Question, ask};
use crate::services::services;
use crate::shell::account;
use crate::song_list::{Drawn, Kind, Start};
use crate::text::{common, files_rows as text};
use crate::things::song_actions::Pick;
use crate::words;

/// If the lengths differ by more than this, the file the user picked is probably
/// another song.
const FAR: Duration = Duration::from_secs(5);

pub fn title_of(song: &LocalSong) -> Arc<str> {
    match song.online.song() {
        Some(online) => online.title.clone(),
        None => song.tags.title.clone(),
    }
}

/// Returns the reason if files cannot be matched to songs right now.
pub fn cannot_match(cx: &App) -> Option<SharedString> {
    if services(cx).network.read(cx).is_offline() {
        return Some(text::match_offline().into());
    }
    (!account::is_signed_in(cx)).then(|| text::match_signed_out().into())
}

pub fn match_file(song: Arc<LocalSong>, cx: &mut App) {
    match cannot_match(cx) {
        Some(why) => toast(cx, Toast::new(why).icon(IconName::WifiOff)),
        None => dialogs::match_file(song, cx),
    }
}

/// Lets the user locate a missing file.
pub fn find_again(song: Arc<LocalSong>, cx: &mut App) {
    choose_paths(Wanted::File, text::pick_file(), cx, move |paths, cx| {
        let Some(path) = paths.into_iter().next() else {
            return;
        };
        cx.spawn(async move |cx| found_again(song, path, cx).await)
            .detach();
    });
}

async fn found_again(song: Arc<LocalSong>, path: PathBuf, cx: &mut gpui::AsyncApp) {
    let looked_at = path.clone();
    let length = cx
        .background_executor()
        .spawn(async move { lapis_files::read(&looked_at).ok()?.duration })
        .await;
    let gap = (length.zip(song.duration)).filter(|(is, was)| is.abs_diff(*was) > FAR);
    cx.update(|cx| {
        let Some((is, was)) = gap else {
            return relocate(&song, path, cx);
        };
        let difference = matching::difference(is, was).unwrap_or_default();
        ask(
            Question {
                title: text::relocate_ask(name_of(&path)).into(),
                text: text::relocate_text(clock(was), clock(is), difference).into(),
                yes: text::relocate_yes().into(),
                is_danger: false,
                then: Rc::new(move |cx| relocate(&song, path.clone(), cx)),
            },
            cx,
        );
    });
}

fn relocate(song: &LocalSong, path: PathBuf, cx: &mut App) {
    let title = title_of(song);
    let answer = services(cx).engine.local().relocate(song.id, path);
    cx.spawn(async move |cx| {
        let answer = answer.await;
        cx.update(|cx| match answer {
            Ok(()) => {
                let said = Toast::new(text::found(title));
                toast(cx, said.icon(IconName::Check));
            }
            Err(error) => toast(cx, words::failed(text::relocate_failed(), &error)),
        });
    })
    .detach();
}

/// Asks before removing songs from the library.
pub fn remove_local(songs: Vec<Arc<LocalSong>>, cx: &mut App) {
    let title = match &*songs {
        [] => return,
        [one] => text::remove_one(title_of(one)),
        many => text::remove_songs(many.len()),
    };
    let here = songs.iter().filter(|song| song.state == FileState::Here);
    let bytes = here.map(|song| song.size).sum();
    dialogs::remove(
        Removal {
            title,
            bytes,
            files: false,
            keep: text::remove_keep().into(),
            drop: text::bin().into(),
            ok: common::remove(),
            then: Rc::new(move |files, cx| take_out(&songs, files, cx)),
        },
        cx,
    );
}

/// Removes songs from the library and shows a toast with an undo button.
pub fn take_out(songs: &[Arc<LocalSong>], files: bool, cx: &mut App) {
    let ids: Vec<FileId> = songs.iter().map(|song| song.id).collect();
    let title = songs.first().map(|song| title_of(song));
    let answer = services(cx).engine.local().remove(ids.clone(), files);
    let said = move |count| match title {
        Some(title) if count == 1 && files => text::removed_binned(title),
        Some(title) if count == 1 => text::removed(title),
        _ if files => text::removed_songs_binned(count),
        _ => common::removed_songs(count),
    };
    let off = Off {
        ids,
        went: files,
        failed: text::remove_failed(),
        not_binned: text::not_binned_songs,
        back: |ids, cx| services(cx).engine.local().restore(ids),
    };
    off.tell(answer, said, cx);
}

/// A short description of why a file does not play.
pub fn problem(song: &LocalSong) -> String {
    match song.state {
        FileState::Unplayable(Problem::Unsupported) => {
            text::unsupported(kind_of(&song.path, song.format))
        }
        FileState::Unplayable(Problem::Damaged) => text::damaged().to_owned(),
        FileState::Missing => common::file_gone().to_owned(),
        FileState::Away => text::disk_away().to_owned(),
        FileState::Here => String::new(),
    }
}

/// The file type, taken from the extension if the format is not recognized.
fn kind_of(path: &Path, format: Format) -> String {
    let extension = path
        .extension()
        .map(|it| it.to_string_lossy().to_uppercase());
    match extension {
        Some(extension) if format == Format::Other => extension,
        _ => format_name(format).to_owned(),
    }
}

pub fn local_facts(song: &LocalSong, cx: &mut App) {
    let is_here = song.state != FileState::Missing && song.state != FileState::Away;
    let mut kind = kind_of(&song.path, song.format);
    if let Some(bitrate) = bitrate(song.bitrate) {
        kind = format!("{kind} · {bitrate}");
    }
    let folder = song.path.parent().unwrap_or(&song.path);
    let mut rows: Vec<(&str, SharedString)> = vec![
        (common::name(), name_of(&song.path).into()),
        (common::place(), shown(folder).into()),
        (common::format(), sealed_note(kind, song.sealed).into()),
        (common::size(), size(song.size).into()),
    ];
    if let Some(length) = song.duration {
        rows.push((common::length(), clock(length).into()));
    }
    if song.cue.is_some() {
        rows.push((text::info_part(), text::info_part_cue().into()));
    }
    rows.push((common::added_at(), day(song.added_at)));
    let online = match song.online.song() {
        Some(online) => named(&online.title, &online.artists).into(),
        None => text::info_online_none().into(),
    };
    rows.push((text::info_online(), online));
    let path = is_here.then(|| song.path.to_path_buf());
    dialogs::tell(Facts { rows, path }, cx);
}

pub struct LocalKind {
    pub source: Source,
}

impl LocalKind {
    fn song(track: Track, cx: &mut App) -> Option<Arc<LocalSong>> {
        let Track::File(id) = track else {
            return None;
        };
        shelf(cx).read(cx).song(id).cloned()
    }

    pub fn songs(picks: &[Pick], cx: &mut App) -> Vec<Arc<LocalSong>> {
        let songs = picks.iter().filter_map(|pick| Self::song(pick.track, cx));
        songs.collect()
    }
}

impl Kind for LocalKind {
    fn dress(&self, row: TrackRow, drawn: &Drawn<'_>, cx: &mut App) -> TrackRow {
        let mut row = if drawn.song.artists.is_empty() {
            row.note(text::no_artist())
        } else {
            drawn.artists(row, cx)
        };
        let Some(song) = Self::song(drawn.track, cx) else {
            return row;
        };
        let away = match song.state {
            FileState::Missing => Some((common::file_gone(), text::file_gone_tip())),
            FileState::Away => Some((text::disk_away(), text::disk_away_tip())),
            _ => None,
        };
        if let Some((mark, tip)) = away {
            row = row.mark(Badge::new(mark), Some(tip)).blocked(mark);
        }
        let mark = Badge::new(format_name(song.format));
        row = row.cell(
            TrackColumn::Format,
            Cell::Mark(mark, bitrate(song.bitrate).map(Into::into)),
        );
        match song.online.song().map(|online| online.id) {
            Some(id) => drawn.keep(drawn.heart(row, id, cx), id, cx),
            None => row.act(
                "keep",
                IconName::ListPlus,
                common::save_to_playlist(),
                None,
                move |_, _, cx| {
                    no_match(text::keep_not_online(), Some(song.clone()), cx);
                },
            ),
        }
    }

    fn stops(&self, track: Track, cx: &mut App) -> bool {
        let Some(song) = Self::song(track, cx) else {
            return false;
        };
        let said = match song.state {
            FileState::Missing => Toast::new(text::not_found(name_of(&song.path)))
                .icon(IconName::FileX)
                .action(text::find(), move |_, cx| find_again(song.clone(), cx)),
            FileState::Away => Toast::new(text::song_disk_away()).icon(IconName::Usb),
            _ => return false,
        };
        toast(cx, said);
        true
    }

    fn menu(&self, picks: Vec<Pick>, start: Start, cx: &mut App) -> Menu {
        let songs = Self::songs(&picks, cx);
        let menu = match &*songs {
            [one] if one.state == FileState::Missing => Menu::new(),
            _ => first_items(&picks, self.source.clone(), start, cx).separator(),
        };
        let online = songs.iter().filter(|song| song.state == FileState::Here);
        let online = online.filter_map(|song| song.online.song());
        let menu = upgrade_item(menu, online.map(|song| (song.id, &song.title)), cx);
        let [song] = &*songs else {
            return menu;
        };
        let info = song.clone();
        let info = icon_item(common::file_info(), IconName::FileText)
            .on_select(move |_, cx| local_facts(&info, cx));
        if song.state == FileState::Missing {
            let song = song.clone();
            let find = icon_item(text::find_file(), IconName::FolderSearch)
                .on_select(move |_, cx| find_again(song.clone(), cx));
            return menu.item(find).item(info);
        }
        let label = if song.online.song().is_some() {
            text::match_wrong()
        } else {
            text::match_online()
        };
        let (path, matched) = (song.path.clone(), song.clone());
        let find = icon_item(label, IconName::Link);
        let find = match cannot_match(cx) {
            Some(_) => find.disabled(true),
            None => find.on_select(move |_, cx| match_file(matched.clone(), cx)),
        };
        menu.item(
            icon_item(common::show_in_folder(), IconName::FolderOpen)
                .disabled(song.state == FileState::Away)
                .on_select(move |_, cx| reveal(&path, cx)),
        )
        .item(find)
        .item(info)
    }
}

/// Removes a folder from the library and shows a toast with an undo button.
pub fn leave_folder(id: FolderId, path: &Path, cx: &mut App) {
    services(cx).engine.local().remove_folder(id);
    let said = Toast::new(text::folder_left(name_of(path))).icon(IconName::Folder);
    let said = said.action(common::undo(), move |_, cx| {
        let answer = services(cx).engine.local().restore_folder(id);
        cx.spawn(async move |cx| {
            if let Err(error) = answer.await {
                cx.update(|cx| toast(cx, words::failed(text::folder_not_back(), &error)));
            }
        })
        .detach();
    });
    toast(cx, said);
}
