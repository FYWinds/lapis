//! What the rows of files look like, and what one can do with them.

mod cloud;
mod downloads;
mod local;

use std::sync::Arc;

use gpui::{App, SharedString, Window};
use lapis_files::LocalSong;
use lapis_model::{Answer, Error, SongId};
use lapis_player::queue::Source;
use lapis_ui::format::Calendar;
use lapis_ui::{IconName, Menu, MenuItem, Toast, toast};

use super::upgrade;
use crate::song_list::Start;
use crate::text::{common, files_rows as text, files_upgrade};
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
    let is_blocked = !picks.iter().any(|pick| pick.is_playable(cx));
    let (icon, label) = song_actions::next_words(cx);
    let next = picks.to_vec();
    let menu = Menu::new()
        .item(
            icon_item(common::play(), IconName::Play)
                .disabled(is_blocked)
                .on_select(move |_, cx| start(cx)),
        )
        .item(
            icon_item(label, icon)
                .disabled(is_blocked)
                .on_select(move |_, cx| song_actions::play_next(&next, source.clone(), cx)),
        )
        .separator();
    let menu = menu.item(song_actions::keep_item(picks, Some(text::unmatched()), cx));
    match picks {
        [one] if one.id().is_some() => song_actions::leads(menu, &one.song),
        _ => menu,
    }
}

/// Having better files of these songs. There is no such item where there is
/// nothing it could be about.
fn upgrade_item<'a>(
    menu: Menu,
    songs: impl Iterator<Item = (SongId, &'a Arc<str>)>,
    cx: &App,
) -> Menu {
    let (ids, titles): (Vec<_>, Vec<_>) = songs.unzip();
    if ids.is_empty() {
        return menu;
    }
    let title = match &*titles {
        [one] => Some(Arc::clone(one)),
        _ => None,
    };
    let is_low = upgrade::is_low(ids.iter().copied(), cx);
    menu.item(
        icon_item(files_upgrade::title(), IconName::ArrowUp)
            .disabled(!is_low)
            .on_select(move |_, cx| upgrade::upgrade(ids.clone(), title.clone(), cx)),
    )
}

fn day(at: i64) -> SharedString {
    Calendar::now().date(at).into()
}

fn no_match(what: &'static str, song: Option<Arc<LocalSong>>, cx: &mut App) {
    let said = Toast::new(what).icon(IconName::Link);
    let said = match song {
        Some(song) => said.action(text::match_song(), move |_, cx| {
            match_file(song.clone(), cx);
        }),
        None => said,
    };
    toast(cx, said);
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
    /// What is said of those whose files did not get into the recycle bin.
    not_binned: fn(usize) -> String,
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
                    let said = (self.not_binned)(failed.len());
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
                toast(cx, said.action(common::undo(), undo));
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
                    let said = text::not_restored(failed.len());
                    toast(cx, words::failed(said, error));
                }
            }
            Err(error) => toast(cx, words::failed(common::not_undone(), &error)),
        });
    })
    .detach();
}

fn bitrate(bits: u32) -> Option<String> {
    (bits > 0).then(|| format!("{} kbps", (bits + 500) / 1000))
}

fn sealed_note(format: String, sealed: bool) -> String {
    if sealed {
        text::info_sealed(format)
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
