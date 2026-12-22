//! What the rows of files look like, and what one can do with them.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, SharedString};
use lapis_files::{DownloadId, Downloaded, FileState, Item, LocalSong, Problem};
use lapis_model::{CloudFile, FileId, FolderId, Quality, SongId, Track};
use lapis_player::queue::Source;
use lapis_ui::format::{Calendar, clock, size, thousands};
use lapis_ui::{
    Badge, BadgeTone, Cell, IconName, Menu, MenuItem, Toast, ToastTone, TrackColumn, TrackRow,
    toast,
};

use super::dialogs::{self, Facts, Removal};
use super::shelf::{format_name, shelf};
use super::{choose_paths, matching, name_of, shown};
use crate::account;
use crate::dialogs::{Question, ask};
use crate::episodes;
use crate::now::{self, quality_name};
use crate::outside::{Wanted, reveal};
use crate::services::services;
use crate::song_actions::{self, Pick};
use crate::song_list::{Drawn, Kind, Start};
use crate::words;

/// Above this a file that was found is probably another song.
const FAR: Duration = Duration::from_secs(5);

fn icon_item(label: impl Into<SharedString>, icon: IconName) -> MenuItem {
    MenuItem::new(label).icon(icon)
}

/// Playing, keeping, and where it leads to: what a menu of files has in common
/// with one of songs.
fn first_items(picks: &[Pick], source: Source, start: Start, cx: &App) -> Menu {
    let is_blocked = !picks.iter().any(Pick::is_playable);
    let (icon, label) = song_actions::next_words(cx);
    let next = picks.to_vec();
    let menu = Menu::new()
        .item(
            icon_item("播放", IconName::Play)
                .disabled(is_blocked)
                .on_select(move |_, cx| start(cx)),
        )
        .item(
            icon_item(label, icon)
                .disabled(is_blocked)
                .on_select(move |_, cx| song_actions::play_next(&next, source.clone(), cx)),
        )
        .separator();
    let menu = menu.item(song_actions::keep_item(picks, Some("没匹配上"), cx));
    match picks {
        [one] if one.id().is_some() => song_actions::leads(menu, &one.song),
        _ => menu,
    }
}

fn no_match(what: &'static str, song: Option<Arc<LocalSong>>, cx: &mut App) {
    let said = Toast::new(what).icon(IconName::Link);
    let said = match song {
        Some(song) => said.action("匹配", move |_, cx| match_file(song.clone(), cx)),
        None => said,
    };
    toast(cx, said);
}

fn title_of(song: &LocalSong) -> Arc<str> {
    match song.online.song() {
        Some(online) => online.title.clone(),
        None => song.tags.title.clone(),
    }
}

fn day(at: i64) -> SharedString {
    Calendar::now().date(at).into()
}

// ---- Music of this machine ----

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

/// What one did, with one or with several: `已移除《…》`.
fn did(word: &str, title: Option<&str>, count: usize, noun: &str) -> String {
    match title {
        Some(title) if count == 1 => format!("{word}《{title}》"),
        _ => format!("{word} {} {noun}", thousands(count)),
    }
}

/// Takes songs out of the library, and says so with a way back.
pub fn take_out(songs: &[Arc<LocalSong>], files: bool, word: &'static str, cx: &mut App) {
    let ids: Vec<FileId> = songs.iter().map(|song| song.id).collect();
    let title = songs.first().map(|song| title_of(song));
    let answer = services(cx).engine.local().remove(ids.clone(), files);
    cx.spawn(async move |cx| {
        let answer = answer.await;
        cx.update(|cx| {
            let failed = match answer {
                Ok(failed) => failed,
                Err(error) => return toast(cx, words::failed("没能移除", &error)),
            };
            let stays: Vec<FileId> = failed.iter().map(|(id, _)| *id).collect();
            let gone: Vec<FileId> = ids.into_iter().filter(|id| !stays.contains(id)).collect();
            if let Some((_, error)) = failed.first() {
                let said = format!("有 {} 首没能放进回收站，还在列表里", stays.len());
                toast(cx, words::failed(said, error));
            }
            if gone.is_empty() {
                return;
            }
            let mut said = did(word, title.as_deref(), gone.len(), "首歌");
            if files {
                said.push_str("，文件在回收站");
            }
            let said = Toast::new(said).icon(IconName::Trash);
            toast(
                cx,
                said.action("撤销", move |_, cx| {
                    let answer = services(cx).engine.local().restore(gone.clone());
                    not_back(answer, files, cx);
                }),
            );
        });
    })
    .detach();
}

/// Says so when files did not come back that went into the recycle bin.
fn not_back<T: Send + 'static>(
    answer: lapis_model::Answer<Vec<(T, lapis_model::Error)>>,
    went: bool,
    cx: &mut App,
) {
    cx.spawn(async move |cx| {
        let answer = answer.await;
        cx.update(|cx| match answer {
            Ok(failed) => {
                if let Some((_, error)) = failed.first().filter(|_| went) {
                    let said = format!("有 {} 个文件没能从回收站拿回来", failed.len());
                    toast(cx, words::failed(said, error));
                }
            }
            Err(error) => toast(cx, words::failed("没能撤销", &error)),
        });
    })
    .detach();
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

fn bitrate(bits: u32) -> Option<String> {
    (bits > 0).then(|| format!("{} kbps", (bits + 500) / 1000))
}

fn sealed_note(format: String, sealed: bool) -> String {
    if sealed {
        format!("{format}，网易云加密的文件，别的播放器打不开")
    } else {
        format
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

fn named(title: &str, artists: &[lapis_model::ArtistRef]) -> String {
    match crate::song_marks::names(artists) {
        artists if artists.is_empty() => title.to_owned(),
        artists => format!("{title} - {artists}"),
    }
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

// ---- Downloads ----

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

fn title(item: &Item) -> Arc<str> {
    match item {
        Item::Song(song) => song.title.clone(),
        Item::Cloud(file) => file.song.title.clone(),
        Item::Episode(episode) => episode.title.clone(),
    }
}

fn load_again(files: &[Arc<Downloaded>], quality: Option<Quality>, cx: &mut App) {
    let ids: Vec<DownloadId> = files.iter().map(|file| file.id).collect();
    let name = files.first().map(|file| title(&file.item));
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
        [one] => format!("删除《{}》？", title(&one.item)),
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
    let name = files.first().map(|file| title(&file.item));
    let is_there = files.iter().any(|file| !file.missing);
    let answer = (services(cx).engine.downloads()).remove(ids.clone(), with_files);
    cx.spawn(async move |cx| {
        let answer = answer.await;
        cx.update(|cx| {
            let failed = match answer {
                Ok(failed) => failed,
                Err(error) => return toast(cx, words::failed("没能删除", &error)),
            };
            let stays: Vec<DownloadId> = failed.iter().map(|(id, _)| *id).collect();
            let gone: Vec<_> = ids.into_iter().filter(|id| !stays.contains(id)).collect();
            if let Some((_, error)) = failed.first() {
                let said = format!("有 {} 个文件没能放进回收站，还在列表里", stays.len());
                toast(cx, words::failed(said, error));
            }
            if gone.is_empty() {
                return;
            }
            let mut said = did("已删除", name.as_deref(), gone.len(), noun);
            if !with_files && is_there {
                said.push_str("，文件还在");
            }
            let said = Toast::new(said).icon(IconName::Trash);
            toast(
                cx,
                said.action("撤销", move |_, cx| {
                    let answer = services(cx).engine.downloads().restore(gone.clone());
                    not_back(answer, with_files && is_there, cx);
                }),
            );
        });
    })
    .detach();
}

fn download_facts(file: &Downloaded, cx: &mut App) {
    let folder = file.path.parent().unwrap_or(&file.path);
    let mut format = format_name(file.format).to_owned();
    if let Some(bitrate) = bitrate(file.bitrate) {
        format = format!("{format} · {bitrate}");
    }
    let length = match &*file.item {
        Item::Song(song) => song.duration,
        Item::Cloud(cloud) => cloud.song.duration,
        Item::Episode(episode) => episode.duration,
    };
    let mut rows: Vec<(&str, SharedString)> = vec![
        ("名字", name_of(&file.path).into()),
        ("位置", shown(folder).into()),
        ("音质", quality_name(file.quality).into()),
        ("格式", sealed_note(format, file.sealed).into()),
        ("大小", size(file.size).into()),
        ("时长", clock(length).into()),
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
            Item::Episode(episode) if episode.published_at > 0 => {
                row.note(day(episode.published_at))
            }
            Item::Episode(_) => row,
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

// ---- The cloud drive ----

/// Finds the file of a song that is in the drive.
pub type FindCloud = Rc<dyn Fn(SongId, &App) -> Option<Arc<CloudFile>>>;

pub struct CloudKind {
    pub source: Source,
    pub find: FindCloud,
    /// Only files that were not found in the catalogue are listed.
    pub unmatched: bool,
}

impl CloudKind {
    fn file(&self, track: Track, cx: &App) -> Option<Arc<CloudFile>> {
        match track {
            Track::Song(id) => (self.find)(id, cx),
            _ => None,
        }
    }
}

pub fn cloud_format(name: &str) -> String {
    let extension = name.rsplit_once('.').map_or("", |(_, extension)| extension);
    extension.to_uppercase()
}

fn cloud_facts(file: &CloudFile, cx: &mut App) {
    let mut format = cloud_format(&file.name);
    if let Some(bitrate) = bitrate(file.bitrate) {
        format = format!("{format} · {bitrate}");
    }
    let online = if file.matched {
        named(&file.song.title, &file.song.artists)
    } else {
        "没有匹配".to_owned()
    };
    let rows = vec![
        ("名字", file.name.clone().into()),
        ("位置", "云盘".into()),
        ("格式", format.into()),
        ("大小", size(file.size).into()),
        ("时长", clock(file.song.duration).into()),
        ("上传时间", day(file.added_at)),
        ("线上的歌", online.into()),
    ];
    dialogs::tell(Facts { rows, path: None }, cx);
}

impl Kind for CloudKind {
    fn dress(&self, row: TrackRow, drawn: &Drawn<'_>, cx: &mut App) -> TrackRow {
        let row = row.in_cloud(false);
        let Some(file) = self.file(drawn.track, cx) else {
            return row;
        };
        let mark = Badge::new(cloud_format(&file.name));
        let row = row.cell(
            TrackColumn::Format,
            Cell::Mark(mark, bitrate(file.bitrate).map(Into::into)),
        );
        if file.matched {
            let id = file.song.id;
            return drawn.keep(drawn.heart(drawn.artists(row), id, cx), id, cx);
        }
        let row = if self.unmatched {
            row
        } else {
            row.mark(
                Badge::new("没匹配上"),
                Some("服务器没有找到它是线上的哪首歌"),
            )
        };
        row.note(file.name.clone())
            .cell(TrackColumn::Album, "")
            .act(
                "keep",
                IconName::ListPlus,
                "收藏到歌单",
                None,
                |_, _, cx| no_match("这个文件还没匹配上，不能收藏到歌单", None, cx),
            )
    }

    fn menu(&self, picks: Vec<Pick>, start: Start, cx: &mut App) -> Menu {
        let files = picks.iter().filter_map(|pick| self.file(pick.track, cx));
        let files: Vec<Arc<CloudFile>> = files.collect();
        let menu = first_items(&picks, self.source.clone(), start, cx).separator();
        let items = files.clone();
        let menu = menu.item(
            icon_item("下载", IconName::Download).on_select(move |_, cx| {
                download_cloud(&items, cx);
            }),
        );
        let [file] = &*files else {
            return menu;
        };
        let file = file.clone();
        menu.item(
            icon_item("文件信息", IconName::FileText)
                .on_select(move |_, cx| cloud_facts(&file, cx)),
        )
    }
}

pub fn download_cloud(files: &[Arc<CloudFile>], cx: &mut App) {
    let one = match files {
        [file] => Some(file.song.title.clone()),
        _ => None,
    };
    let items = files.iter().map(|file| Item::Cloud((**file).clone()));
    song_actions::download_items(items.collect(), one, ("首歌", "这些歌"), cx);
}

pub fn failed_toast(title: impl Into<SharedString>, why: impl Into<SharedString>) -> Toast {
    let toast = Toast::new(title).description(why);
    toast.tone(ToastTone::Error)
}
