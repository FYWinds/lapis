//! What the rows of files look like, and what one can do with them.

mod cloud;
mod downloads;
mod local;

use std::sync::Arc;

use gpui::{App, SharedString, Window};
use lapis_files::LocalSong;
use lapis_model::{Answer, Error};
use lapis_player::queue::Source;
use lapis_ui::format::{Calendar, thousands};
use lapis_ui::{IconName, Menu, MenuItem, Toast, toast};

use crate::song_list::Start;
use crate::things::song_actions::{self, Pick};
use crate::words;

pub use self::cloud::{CloudKind, FindCloud, cloud_format, download_cloud};
pub use self::downloads::{DownloadKind, delete_downloads};
pub use self::local::{
    LocalKind, cannot_match, find_again, leave_folder, match_file, problem, remove_local, take_out,
    title_of,
};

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

fn day(at: i64) -> SharedString {
    Calendar::now().date(at).into()
}

fn no_match(what: &'static str, song: Option<Arc<LocalSong>>, cx: &mut App) {
    let said = Toast::new(what).icon(IconName::Link);
    let said = match song {
        Some(song) => said.action("匹配", move |_, cx| match_file(song.clone(), cx)),
        None => said,
    };
    toast(cx, said);
}

/// What one did, with one or with several: `已移除《…》`.
fn did(word: &str, title: Option<&str>, count: usize, noun: &str) -> String {
    match title {
        Some(title) if count == 1 => format!("{word}《{title}》"),
        _ => format!("{word} {} {noun}", thousands(count)),
    }
}

/// Those that something could not be done with, and why.
type Failed<T> = Vec<(T, Error)>;

/// Things that are taken off a list, and maybe their files with them.
struct Off<T: 'static> {
    ids: Vec<T>,
    /// Their files are in the recycle bin now.
    went: bool,
    /// What is said if none of them went.
    failed: &'static str,
    unit: &'static str,
    back: fn(Vec<T>, &App) -> Answer<Failed<T>>,
}

impl<T: Copy + PartialEq + Send> Off<T> {
    /// Says how it went, with a way back. `said` is told how many are gone.
    fn tell(
        self,
        answer: Answer<Failed<T>>,
        said: impl FnOnce(usize) -> String + 'static,
        cx: &mut App,
    ) {
        cx.spawn(async move |cx| {
            let answer = answer.await;
            cx.update(|cx| {
                let failed = match answer {
                    Ok(failed) => failed,
                    Err(error) => return toast(cx, words::failed(self.failed, &error)),
                };
                if let Some((_, error)) = failed.first() {
                    let (count, unit) = (failed.len(), self.unit);
                    let said = format!("有 {count} {unit}没能放进回收站，还在列表里");
                    toast(cx, words::failed(said, error));
                }
                let stays = |id: &T| failed.iter().any(|(it, _)| it == id);
                let gone: Vec<T> = self.ids.into_iter().filter(|id| !stays(id)).collect();
                if gone.is_empty() {
                    return;
                }
                let said = Toast::new(said(gone.len())).icon(IconName::Trash);
                let undo = move |_: &mut Window, cx: &mut App| {
                    not_back((self.back)(gone.clone(), cx), self.went, cx);
                };
                toast(cx, said.action("撤销", undo));
            });
        })
        .detach();
    }
}

/// Says so when files did not come back that went into the recycle bin.
pub fn not_back<T: Send + 'static>(answer: Answer<Failed<T>>, went: bool, cx: &mut App) {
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

fn named(title: &str, artists: &[lapis_model::ArtistRef]) -> String {
    match crate::things::song_marks::names(artists) {
        artists if artists.is_empty() => title.to_owned(),
        artists => format!("{title} - {artists}"),
    }
}
