//! What was downloaded.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, SharedString};
use lapis_files::{DownloadId, Downloaded, Item};
use lapis_model::{Quality, Track};
use lapis_player::queue::Source;
use lapis_ui::format::{clock, size, thousands};
use lapis_ui::{
    Badge, BadgeTone, Cell, IconName, Menu, MenuItem, Toast, TrackColumn, TrackRow, toast,
};

use super::super::dialogs::{self, Facts, Removal};
use super::super::shelf::{format_name, shelf};
use super::super::{name_of, shown};
use super::{Off, bitrate, day, did, first_items, icon_item, named, sealed_note};
use crate::app::outside::reveal;
use crate::playing::now::{self, quality_name};
use crate::services::services;
use crate::song_list::{Drawn, Kind, Start};
use crate::things::episodes;
use crate::things::song_actions::Pick;
use crate::words;

/// What a new download of a file may come in.
const QUALITIES: [Quality; 3] = [Quality::ExHigh, Quality::Lossless, Quality::HiRes];

pub struct DownloadKind {
    pub source: Source,
}

impl DownloadKind {
    fn file(track: Track, cx: &mut App) -> Option<Arc<Downloaded>> {
        let state = shelf(cx).read(cx).downloads();
        // Those that are gone are not found by what they play.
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
            Ok(jobs) if jobs.is_empty() => toast(cx, Toast::new("已经在下载了")),
            Ok(jobs) => {
                let said = did("重新下载", name.as_deref(), jobs.len(), "首");
                toast(cx, Toast::new(said).icon(IconName::Download));
            }
            Err(error) => toast(cx, words::failed("没能下载", &error)),
        });
    })
    .detach();
}

/// Asks before downloads are deleted.
pub fn delete_downloads(files: Vec<Arc<Downloaded>>, cx: &mut App) {
    let is_episode = |file: &Arc<Downloaded>| matches!(*file.item, Item::Episode(_));
    let noun = if files.iter().all(is_episode) {
        "期节目"
    } else {
        "首歌"
    };
    let question = match &*files {
        [] => return,
        [one] => format!("删除《{}》？", one.item.title()),
        many => format!("删除 {} {noun}？", thousands(many.len())),
    };
    let here = files.iter().filter(|file| !file.missing);
    let bytes: u64 = here.map(|file| file.size).sum();
    let folder = &shelf(cx).read(cx).downloads().folder;
    let keep = if bytes == 0 {
        "文件已经不在了，只从「下载」里去掉".to_owned()
    } else {
        format!("只从「下载」里去掉，文件留在 {}", shown(folder))
    };
    dialogs::remove(
        Removal {
            title: question,
            bytes,
            files: true,
            keep: keep.into(),
            drop: "想找回来，可以去回收站还原".into(),
            ok: "删除",
            then: Rc::new(move |with_files, cx| delete(&files, with_files, noun, cx)),
        },
        cx,
    );
}

fn delete(files: &[Arc<Downloaded>], with_files: bool, noun: &'static str, cx: &mut App) {
    let ids: Vec<DownloadId> = files.iter().map(|file| file.id).collect();
    let name = files.first().map(|file| file.item.title().clone());
    let is_there = files.iter().any(|file| !file.missing);
    let answer = (services(cx).engine.downloads()).remove(ids.clone(), with_files);
    let said = move |count| {
        let said = did("已删除", name.as_deref(), count, noun);
        said + if !with_files && is_there {
            "，文件还在"
        } else {
            ""
        }
    };
    let off = Off {
        ids,
        went: with_files && is_there,
        failed: "没能删除",
        unit: "个文件",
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
        ("名字", name_of(&file.path).into()),
        ("位置", shown(folder).into()),
        ("音质", quality_name(file.quality).into()),
        ("格式", sealed_note(format, file.sealed).into()),
        ("大小", size(file.size).into()),
        ("时长", clock(file.item.duration()).into()),
        ("下载时间", day(file.finished_at)),
    ];
    match &*file.item {
        Item::Song(song) => rows.push(("线上的歌", named(&song.title, &song.artists).into())),
        Item::Episode(episode) => rows.push(("播客", episode.podcast.title.clone().into())),
        Item::Cloud(_) => rows.push(("来自", "云盘".into())),
    }
    if file.untagged {
        rows.push(("标签", "歌名和歌手没能写进这个文件".into()));
    }
    let path = (!file.missing).then(|| file.path.to_path_buf());
    dialogs::tell(Facts { rows, path }, cx);
}

/// Another quality to have a downloaded song in.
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
            _ if drawn.song.artists.is_empty() => row.note("没有歌手信息"),
            _ => drawn.artists(row),
        };
        if file.missing {
            row = row
                .mark(
                    Badge::new("文件不见了"),
                    Some("这个文件被移走、改名或者删掉了"),
                )
                .blocked("文件不见了");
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
        let said = Toast::new(format!("文件夹里没有 {} 了", name_of(&file.path)));
        let said = said.icon(IconName::FileX).action("重新下载", move |_, cx| {
            load_again(std::slice::from_ref(&file), None, cx);
        });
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
                icon_item("重新下载", IconName::Download)
                    .on_select(move |_, cx| load_again(&missing, None, cx)),
            )
        };
        let [file] = &*files else {
            return menu;
        };
        let menu = if episodes.is_empty() && !file.missing {
            menu.item(
                icon_item("换个音质重新下载", IconName::RefreshCw).submenu(quality_menu(file, cx)),
            )
        } else {
            menu
        };
        let menu = if file.missing {
            menu
        } else {
            let path = file.path.clone();
            menu.item(
                icon_item("在资源管理器里打开", IconName::FolderOpen)
                    .on_select(move |_, cx| reveal(&path, cx)),
            )
        };
        let file = file.clone();
        menu.item(
            icon_item("文件信息", IconName::FileText)
                .on_select(move |_, cx| download_facts(&file, cx)),
        )
    }
}
