//! The music of this machine.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, SharedString};
use lapis_files::{FileState, LocalSong, Problem};
use lapis_model::{FileId, FolderId, Track};
use lapis_player::queue::Source;
use lapis_ui::format::{clock, size, thousands};
use lapis_ui::{Badge, Cell, IconName, Menu, Toast, TrackColumn, TrackRow, toast};

use super::super::dialogs::{self, Facts, Removal};
use super::super::shelf::{format_name, shelf};
use super::super::{choose_paths, matching, name_of, shown};
use super::{Off, bitrate, day, did, first_items, icon_item, named, no_match, sealed_note};
use crate::app::outside::{Wanted, reveal};
use crate::dialogs::{Question, ask};
use crate::services::services;
use crate::shell::account;
use crate::song_list::{Drawn, Kind, Start};
use crate::things::song_actions::Pick;
use crate::words;

/// Above this a file that was found is probably another song.
const FAR: Duration = Duration::from_secs(5);

pub fn title_of(song: &LocalSong) -> Arc<str> {
    match song.online.song() {
        Some(online) => online.title.clone(),
        None => song.tags.title.clone(),
    }
}

/// Why nobody can say now which song a file is.
pub fn cannot_match(cx: &App) -> Option<SharedString> {
    if services(cx).network.read(cx).is_offline() {
        return Some("没有网络，暂时不能匹配".into());
    }
    (!account::is_signed_in(cx)).then(|| "登录后才能匹配".into())
}

pub fn match_file(song: Arc<LocalSong>, cx: &mut App) {
    match cannot_match(cx) {
        Some(why) => toast(cx, Toast::new(why).icon(IconName::WifiOff)),
        None => dialogs::match_file(song, cx),
    }
}

/// Has the user show where a file is now that is not where it was.
pub fn find_again(song: Arc<LocalSong>, cx: &mut App) {
    choose_paths(Wanted::File, "就是它", cx, move |paths, cx| {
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
        let text = format!(
            "原来的长 {}，这个长 {}，{}。可能是另一首歌。",
            clock(was),
            clock(is),
            matching::difference(is, was).unwrap_or_default(),
        );
        ask(
            Question {
                title: format!("还要用「{}」吗？", name_of(&path)).into(),
                text: text.into(),
                yes: "就用它".into(),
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
                let said = Toast::new(format!("找回了《{title}》"));
                toast(cx, said.icon(IconName::Check));
            }
            Err(error) => toast(cx, words::failed("没能换成这个文件", &error)),
        });
    })
    .detach();
}

/// Asks before songs are taken out of the library.
pub fn remove_local(songs: Vec<Arc<LocalSong>>, cx: &mut App) {
    let title = match &*songs {
        [] => return,
        [one] => format!("从本地音乐移除《{}》？", title_of(one)),
        many => format!("从本地音乐移除 {} 首歌？", thousands(many.len())),
    };
    let here = songs.iter().filter(|song| song.state == FileState::Here);
    let bytes = here.map(|song| song.size).sum();
    dialogs::remove(
        Removal {
            title,
            bytes,
            files: false,
            keep: "文件留在原来的地方，以后扫描也不会再加回来".into(),
            drop: "想找回来，可以去回收站还原".into(),
            ok: "移除",
            then: Rc::new(move |files, cx| take_out(&songs, files, "已移除", cx)),
        },
        cx,
    );
}

/// Takes songs out of the library, and says so with a way back.
pub fn take_out(songs: &[Arc<LocalSong>], files: bool, word: &'static str, cx: &mut App) {
    let ids: Vec<FileId> = songs.iter().map(|song| song.id).collect();
    let title = songs.first().map(|song| title_of(song));
    let answer = services(cx).engine.local().remove(ids.clone(), files);
    let said = move |count| {
        let said = did(word, title.as_deref(), count, "首歌");
        said + if files { "，文件在回收站" } else { "" }
    };
    let off = Off {
        ids,
        went: files,
        failed: "没能移除",
        unit: "首",
        back: |ids, cx| services(cx).engine.local().restore(ids),
    };
    off.tell(answer, said, cx);
}

/// Why a file does not play, in a few words.
pub fn problem(song: &LocalSong) -> String {
    match song.state {
        FileState::Unplayable(Problem::Unsupported) => {
            format!("不支持 {}", kind_of(&song.path, format_name(song.format)))
        }
        FileState::Unplayable(Problem::Damaged) => "文件是坏的，读到一半就断了".to_owned(),
        FileState::Missing => "文件不见了".to_owned(),
        FileState::Away => "磁盘没有连接".to_owned(),
        FileState::Here => String::new(),
    }
}

/// What kind of file it is, by its name if nothing else tells.
fn kind_of(path: &Path, format: &str) -> String {
    let extension = path
        .extension()
        .map(|it| it.to_string_lossy().to_uppercase());
    match extension {
        Some(extension) if format == "其他" => extension,
        _ => format.to_owned(),
    }
}

pub fn local_facts(song: &LocalSong, cx: &mut App) {
    let is_here = song.state != FileState::Missing && song.state != FileState::Away;
    let mut kind = kind_of(&song.path, format_name(song.format));
    if let Some(bitrate) = bitrate(song.bitrate) {
        kind = format!("{kind} · {bitrate}");
    }
    let folder = song.path.parent().unwrap_or(&song.path);
    let mut rows: Vec<(&str, SharedString)> = vec![
        ("名字", name_of(&song.path).into()),
        ("位置", shown(folder).into()),
        ("格式", sealed_note(kind, song.sealed).into()),
        ("大小", size(song.size).into()),
    ];
    if let Some(length) = song.duration {
        rows.push(("时长", clock(length).into()));
    }
    if song.cue.is_some() {
        rows.push(("片段", "整张专辑在一个文件里，这是其中一首".into()));
    }
    rows.push(("加入时间", day(song.added_at)));
    let online = match song.online.song() {
        Some(online) => named(&online.title, &online.artists).into(),
        None => "没有匹配".into(),
    };
    rows.push(("线上的歌", online));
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
            row.note("没有歌手信息")
        } else {
            drawn.artists(row)
        };
        let Some(song) = Self::song(drawn.track, cx) else {
            return row;
        };
        let away = match song.state {
            FileState::Missing => Some(("文件不见了", "这个文件被移走、改名或者删掉了")),
            FileState::Away => Some(("磁盘没有连接", "连上以后就能播放")),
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
                "收藏到歌单",
                None,
                move |_, _, cx| {
                    let why = "这个文件还没对上线上的歌，不能收藏到歌单";
                    no_match(why, Some(song.clone()), cx);
                },
            ),
        }
    }

    fn stops(&self, track: Track, cx: &mut App) -> bool {
        let Some(song) = Self::song(track, cx) else {
            return false;
        };
        let said = match song.state {
            FileState::Missing => Toast::new(format!("找不到 {}", name_of(&song.path)))
                .icon(IconName::FileX)
                .action("找回", move |_, cx| find_again(song.clone(), cx)),
            FileState::Away => Toast::new("这首歌所在的磁盘没有连接").icon(IconName::Usb),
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
        let [song] = &*songs else {
            return menu;
        };
        let info = song.clone();
        let info = icon_item("文件信息", IconName::FileText)
            .on_select(move |_, cx| local_facts(&info, cx));
        if song.state == FileState::Missing {
            let song = song.clone();
            let find = icon_item("找回文件…", IconName::FolderSearch)
                .on_select(move |_, cx| find_again(song.clone(), cx));
            return menu.item(find).item(info);
        }
        let label = if song.online.song().is_some() {
            "匹配得不对…"
        } else {
            "匹配线上的歌…"
        };
        let (path, matched) = (song.path.clone(), song.clone());
        let find = icon_item(label, IconName::Link);
        let find = match cannot_match(cx) {
            Some(_) => find.disabled(true),
            None => find.on_select(move |_, cx| match_file(matched.clone(), cx)),
        };
        menu.item(
            icon_item("在资源管理器里打开", IconName::FolderOpen)
                .disabled(song.state == FileState::Away)
                .on_select(move |_, cx| reveal(&path, cx)),
        )
        .item(find)
        .item(info)
    }
}

/// Takes a folder out of the library, with a way back.
pub fn leave_folder(id: FolderId, path: &Path, cx: &mut App) {
    services(cx).engine.local().remove_folder(id);
    let said = Toast::new(format!("「{}」移走了，文件没有动", name_of(path)));
    let said = said.icon(IconName::Folder).action("撤销", move |_, cx| {
        let answer = services(cx).engine.local().restore_folder(id);
        cx.spawn(async move |cx| {
            if let Err(error) = answer.await {
                cx.update(|cx| toast(cx, words::failed("没能加回来", &error)));
            }
        })
        .detach();
    });
    toast(cx, said);
}
