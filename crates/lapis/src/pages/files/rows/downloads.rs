//! Rows for downloaded files.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, SharedString, Window};
use lapis_files::{DownloadId, Downloaded, Item};
use lapis_model::{Quality, Track};
use lapis_player::queue::Source;
use lapis_ui::format::{clock, size, thousands};
use lapis_ui::{
    Badge, BadgeTone, Cell, IconName, Menu, MenuItem, Toast, TrackColumn, TrackRow, toast,
};

use super::super::dialogs::{self, Facts, Removal};
use super::super::shelf::{format_name, shelf};
use super::super::{name_of, shown, tagging};
use super::{Off, bitrate, day, first_items, icon_item, named, sealed_note, upgrade_item};
use crate::app::outside::reveal;
use crate::playing::now::{self, quality_name};
use crate::services::services;
use crate::song_list::{Drawn, Kind, Start};
use crate::text::{common, files_rows as text, files_tags};
use crate::things::episodes;
use crate::things::song_actions::Pick;
use crate::words;

/// The qualities offered for downloading a file again.
const QUALITIES: [Quality; 3] = [Quality::ExHigh, Quality::Lossless, Quality::HiRes];

pub struct DownloadKind {
    pub source: Source,
}

impl DownloadKind {
    fn file(track: Track, cx: &mut App) -> Option<Arc<Downloaded>> {
        let state = shelf(cx).read(cx).downloads();
        // `file_of` does not return missing files.
        let gone = || (state.files().iter()).find(|it| it.missing && it.item.track() == track);
        state.file_of(track).or_else(gone).cloned()
    }

    pub fn files(picks: &[Pick], cx: &mut App) -> Vec<Arc<Downloaded>> {
        let files = picks.iter().filter_map(|pick| Self::file(pick.track, cx));
        files.collect()
    }
}

fn load_again(files: &[Arc<Downloaded>], quality: Option<Quality>, cx: &mut App) {
    let ids: Vec<DownloadId> = files.iter().map(|file| file.id).collect();
    let name = files.first().map(|file| file.item.title().clone());
    let answer = services(cx).engine.downloads().redo(ids, quality);
    cx.spawn(async move |cx| {
        let answer = answer.await;
        cx.update(|cx| match answer {
            Ok(jobs) if jobs.is_empty() => toast(cx, Toast::new(text::loading_already())),
            Ok(jobs) => {
                let said = match name {
                    Some(title) if jobs.len() == 1 => text::loading_again(title),
                    _ => text::loading_again_many(jobs.len()),
                };
                toast(cx, Toast::new(said).icon(IconName::Download));
            }
            Err(error) => toast(cx, words::failed(text::load_failed(), &error)),
        });
    })
    .detach();
}

/// Asks before deleting downloads.
pub fn delete_downloads(files: Vec<Arc<Downloaded>>, cx: &mut App) {
    let is_episode = |file: &Arc<Downloaded>| matches!(*file.item, Item::Episode(_));
    let are_episodes = files.iter().all(is_episode);
    let question = match &*files {
        [] => return,
        [one] => text::delete_one(one.item.title()),
        many if are_episodes => text::delete_episodes(many.len()),
        many => text::delete_songs(many.len()),
    };
    let here = files.iter().filter(|file| !file.missing);
    let bytes: u64 = here.map(|file| file.size).sum();
    let folder = &shelf(cx).read(cx).downloads().folder;
    let keep = if bytes == 0 {
        text::delete_keep_gone().to_owned()
    } else {
        text::delete_keep(shown(folder))
    };
    dialogs::remove(
        Removal {
            title: question,
            bytes,
            files: true,
            keep: keep.into(),
            drop: text::bin().into(),
            ok: common::delete(),
            then: Rc::new(move |with_files, cx| delete(&files, with_files, are_episodes, cx)),
        },
        cx,
    );
}

fn delete(files: &[Arc<Downloaded>], with_files: bool, are_episodes: bool, cx: &mut App) {
    let ids: Vec<DownloadId> = files.iter().map(|file| file.id).collect();
    let name = files.first().map(|file| file.item.title().clone());
    let is_there = files.iter().any(|file| !file.missing);
    let answer = (services(cx).engine.downloads()).remove(ids.clone(), with_files);
    let is_kept = !with_files && is_there;
    let said = move |count| match name {
        Some(title) if count == 1 && is_kept => text::deleted_kept(title),
        Some(title) if count == 1 => text::deleted(title),
        _ => {
            let count = thousands(count);
            match (are_episodes, is_kept) {
                (true, true) => text::deleted_episodes_kept(count),
                (true, false) => text::deleted_episodes(count),
                (false, true) => text::deleted_songs_kept(count),
                (false, false) => common::deleted_songs(count),
            }
        }
    };
    let off = Off {
        ids,
        went: with_files && is_there,
        failed: text::delete_failed(),
        not_binned: text::not_binned_files,
        back: |ids, cx| services(cx).engine.downloads().restore(ids),
    };
    off.tell(answer, said, cx);
}

fn download_facts(file: &Downloaded, cx: &mut App) {
    let folder = file.path.parent().unwrap_or(&file.path);
    let mut format = format_name(file.format).to_owned();
    if let Some(bitrate) = bitrate(file.bitrate) {
        format = format!("{format} · {bitrate}");
    }
    let mut rows: Vec<(&str, SharedString)> = vec![
        (common::name(), name_of(&file.path).into()),
        (common::place(), shown(folder).into()),
        (common::quality(), quality_name(file.quality).into()),
        (common::format(), sealed_note(format, file.sealed).into()),
        (common::size(), size(file.size).into()),
        (common::length(), clock(file.item.duration()).into()),
        (common::downloaded_at(), day(file.finished_at)),
    ];
    match &*file.item {
        Item::Song(song) => {
            rows.push((
                text::info_online(),
                named(&song.title, &song.artists).into(),
            ));
        }
        Item::Episode(episode) => {
            rows.push((common::podcast(), episode.podcast.title.clone().into()));
        }
        Item::Cloud(_) => rows.push((text::info_from(), common::cloud().into())),
    }
    if file.untagged {
        rows.push((text::info_tags(), text::info_tags_failed().into()));
    }
    let path = (!file.missing).then(|| file.path.to_path_buf());
    dialogs::tell(Facts { rows, path }, cx);
}

/// Adds a menu item for adding missing tags to the files, unless all of them are
/// episodes.
fn tags_item(menu: Menu, files: &[Arc<Downloaded>]) -> Menu {
    if files
        .iter()
        .all(|file| matches!(*file.item, Item::Episode(_)))
    {
        return menu;
    }
    let files: Vec<_> = files
        .iter()
        .filter(|file| file.takes_tags())
        .cloned()
        .collect();
    menu.item(
        icon_item(files_tags::title(), IconName::Tag)
            .disabled(files.is_empty())
            .on_select(move |_, cx| tagging::ask(files.clone(), cx)),
    )
}

/// A menu for downloading a song again in another quality.
fn quality_menu(file: &Arc<Downloaded>, cx: &App) -> Menu {
    QUALITIES.into_iter().fold(Menu::new(), |menu, quality| {
        let files = vec![file.clone()];
        let is_this = quality == file.quality;
        let item = MenuItem::new(quality_name(quality))
            .checked(is_this)
            .on_select(move |_, cx| load_again(&files, Some(quality), cx));
        menu.item(match now::missing_membership(quality, cx) {
            Some(needed) => item.disabled(true).hint(needed),
            None => item.disabled(is_this),
        })
    })
}

impl Kind for DownloadKind {
    fn dress(&self, row: TrackRow, drawn: &Drawn<'_>, cx: &mut App) -> TrackRow {
        let Some(file) = Self::file(drawn.track, cx) else {
            return row;
        };
        let mut row = match &*file.item {
            Item::Episode(episode) => match episode.published_at {
                Some(at) => row.note(day(at)),
                None => row,
            },
            _ if drawn.song.artists.is_empty() => row.note(text::no_artist()),
            _ => drawn.artists(row, cx),
        };
        if file.missing {
            row = row
                .mark(Badge::new(common::file_gone()), Some(text::file_gone_tip()))
                .blocked(common::file_gone());
        }
        let mark = Badge::new(quality_name(file.quality)).tone(BadgeTone::Line);
        let tip = Some(format_name(file.format).into());
        row = row.cell(TrackColumn::Format, Cell::Mark(mark, tip));
        match drawn.track {
            Track::Song(id) if !drawn.song.is_only_in_cloud() => {
                drawn.keep(drawn.heart(row, id, cx), id, cx)
            }
            _ => row,
        }
    }

    fn stops(&self, track: Track, cx: &mut App) -> bool {
        let Some(file) = Self::file(track, cx).filter(|file| file.missing) else {
            return false;
        };
        let said = Toast::new(text::not_in_folder(name_of(&file.path)));
        let again = move |_: &mut Window, cx: &mut App| {
            load_again(std::slice::from_ref(&file), None, cx);
        };
        let said = said.icon(IconName::FileX).action(text::load_again(), again);
        toast(cx, said);
        true
    }

    fn menu(&self, picks: Vec<Pick>, start: Start, cx: &mut App) -> Menu {
        let files = Self::files(&picks, cx);
        let episodes: Vec<_> = (files.iter())
            .filter_map(|file| match &*file.item {
                Item::Episode(episode) => Some(Arc::new(episode.clone())),
                _ => None,
            })
            .collect();
        let menu = if episodes.is_empty() {
            first_items(&picks, self.source.clone(), start, cx)
        } else {
            episodes::menu(episodes.clone(), self.source.clone(), start, cx)
        };
        let menu = menu.separator();
        let missing: Vec<_> = files.iter().filter(|it| it.missing).cloned().collect();
        let menu = if missing.is_empty() {
            menu
        } else {
            menu.item(
                icon_item(text::load_again(), IconName::Download)
                    .on_select(move |_, cx| load_again(&missing, None, cx)),
            )
        };
        let songs = files.iter().filter_map(|file| match &*file.item {
            Item::Song(song) => Some(song),
            Item::Cloud(_) | Item::Episode(_) => None,
        });
        let menu = upgrade_item(menu, songs.map(|song| (song.id, &song.title)), cx);
        let menu = tags_item(menu, &files);
        let [file] = &*files else {
            return menu;
        };
        let menu = if episodes.is_empty() && !file.missing {
            menu.item(
                icon_item(text::other_quality(), IconName::RefreshCw)
                    .submenu(quality_menu(file, cx)),
            )
        } else {
            menu
        };
        let menu = if file.missing {
            menu
        } else {
            let path = file.path.clone();
            menu.item(
                icon_item(common::show_in_folder(), IconName::FolderOpen)
                    .on_select(move |_, cx| reveal(&path, cx)),
            )
        };
        let file = file.clone();
        menu.item(
            icon_item(common::file_info(), IconName::FileText)
                .on_select(move |_, cx| download_facts(&file, cx)),
        )
    }
}
