//! Better files for local songs whose quality is below the download quality in
//! the settings.

use std::collections::HashSet;
use std::sync::Arc;

use gpui::{App, AsyncApp};
use lapis_files::{FileState, Item, Upgrade};
use lapis_model::{Error, Quality, Song, SongId, Track};
use lapis_ui::{IconName, Toast, toast};

use super::dialogs;
use super::shelf::{guess_size, shelf};
use crate::services::services;
use crate::shell::navigator;
use crate::shell::route::Route;
use crate::text::{common, files_upgrade as text};
use crate::words;

/// Maximum number of songs per request.
pub const LOT: usize = 500;

/// The songs that this account can download in a better quality.
#[derive(Clone, Default)]
pub struct Plan {
    pub songs: Vec<Upgrade>,
    /// Estimated size of the new files.
    pub bytes: u64,
}

/// Returns the songs whose files are below the wanted quality.
fn low(songs: impl IntoIterator<Item = SongId>, cx: &App) -> Vec<(SongId, Quality)> {
    let wanted = services(cx).settings.read(cx).downloads.quality;
    let engine = &services(cx).engine;
    let mut seen = HashSet::new();
    let songs = songs.into_iter().filter(|id| seen.insert(*id));
    songs
        .filter_map(|id| {
            let quality = engine.file_of(Track::Song(id))?.quality();
            (quality < wanted).then_some((id, quality))
        })
        .collect()
}

/// Whether any of these songs has a file below the wanted quality.
pub fn is_low(songs: impl IntoIterator<Item = SongId>, cx: &App) -> bool {
    !low(songs, cx).is_empty()
}

impl Plan {
    fn take(&mut self, songs: Vec<Song>, files: &[(SongId, Quality)], wanted: Quality) {
        for song in songs {
            let access = &song.access;
            let Some(keeps) = access.keeps else {
                continue;
            };
            let best = access
                .best
                .map_or(keeps, |best| best.min(keeps))
                .min(wanted);
            let file = files.iter().find(|(id, _)| *id == song.id);
            let Some(&(_, from)) = file.filter(|(_, from)| *from < best) else {
                continue;
            };
            self.bytes += guess_size(best, song.duration);
            let item = Item::Song(song);
            self.songs.push(Upgrade { item, from });
        }
    }
}

/// Asks the service which songs have a better version. Calls `tell` with the
/// number of songs checked so far.
pub async fn look(
    files: Vec<(SongId, Quality)>,
    mut tell: impl FnMut(usize, &mut App),
    cx: &mut AsyncApp,
) -> Result<Plan, Error> {
    let mut plan = Plan::default();
    let mut done = 0;
    for lot in files.chunks(LOT) {
        let ids = lot.iter().map(|(id, _)| *id).collect();
        let (songs, wanted) = cx.update(|cx| {
            let services = services(cx);
            let wanted = services.settings.read(cx).downloads.quality;
            (services.ask(|it| it.songs(ids)), wanted)
        });
        plan.take(songs.await?, lot, wanted);
        done += lot.len();
        cx.update(|cx| tell(done, cx));
    }
    Ok(plan)
}

/// Adds the songs to the downloads and shows a toast. `title` is set if there is
/// only one song.
pub fn begin(plan: Plan, title: Option<Arc<str>>, cx: &mut App) {
    let quality = services(cx).settings.read(cx).downloads.quality;
    let answer = services(cx).engine.downloads().upgrade(plan.songs, quality);
    cx.spawn(async move |cx| {
        let answer = answer.await;
        cx.update(|cx| {
            let said = match (answer, title) {
                (Err(error), _) => return toast(cx, words::failed(text::failed(), &error)),
                (Ok(_), Some(title)) => text::begun(title),
                (Ok(jobs), None) => text::begun_songs(jobs.len()),
            };
            let said = Toast::new(said).icon(IconName::Download);
            let said = said.action(common::see(), |_, cx| navigator::go(Route::Downloads, cx));
            toast(cx, said);
        });
    })
    .detach();
}

/// Downloads better files for a few songs, or shows that there are none.
pub fn upgrade(songs: Vec<SongId>, title: Option<Arc<str>>, cx: &mut App) {
    let files = low(songs, cx);
    cx.spawn(async move |cx| {
        let plan = look(files, |_, _| {}, cx).await;
        cx.update(|cx| match (plan, title) {
            (Err(error), _) => toast(cx, words::failed(text::failed(), &error)),
            (Ok(plan), Some(title)) if plan.songs.is_empty() => {
                toast(cx, Toast::new(text::begun_none(title)));
            }
            (Ok(plan), None) if plan.songs.is_empty() => {
                toast(cx, Toast::new(text::begun_none_of_songs()));
            }
            (Ok(plan), title) => begin(plan, title, cx),
        });
    })
    .detach();
}

/// Looks for better files of all downloaded songs and asks before downloading.
pub fn upgrade_downloads(cx: &mut App) {
    let state = shelf(cx).read(cx).downloads().clone();
    let songs = state.files().iter().filter_map(|file| match &*file.item {
        Item::Song(song) => Some(song.id),
        Item::Cloud(_) | Item::Episode(_) => None,
    });
    let files = low(songs, cx);
    dialogs::upgrade(files, cx);
}

/// Like [`upgrade_downloads`], but for the music library.
pub fn upgrade_library(cx: &mut App) {
    let state = shelf(cx).read(cx).local().clone();
    let songs = state.songs.all().iter();
    let songs = songs.filter(|song| song.state == FileState::Here);
    let songs = songs.filter_map(|song| Some(song.online.song()?.id));
    let files = low(songs, cx);
    dialogs::upgrade(files, cx);
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_better_for_this_account_is_in_the_plan() {
        use Quality::*;

        let songs = lapis_fixtures::picks(SongId(100_321), 5).songs;
        let cases = [
            // The current quality, the best available, and the best this account
            // can download.
            (Standard, Some(HiRes), Some(HiRes)),
            (ExHigh, Some(HiRes), Some(ExHigh)),
            (ExHigh, Some(HiRes), None),
            (ExHigh, Some(ExHigh), Some(HiRes)),
            (Lossless, Some(HiRes), Some(HiRes)),
        ];
        let mut plan = Plan::default();
        let (mut files, mut asked) = (Vec::new(), Vec::new());
        for (mut song, (has, best, keeps)) in songs.into_iter().zip(cases) {
            (song.access.best, song.access.keeps) = (best, keeps);
            files.push((song.id, has));
            asked.push(song);
        }
        let first = asked[0].clone();
        plan.take(asked, &files, Lossless);
        let [Upgrade { item, from }] = &plan.songs[..] else {
            panic!("{} songs", plan.songs.len());
        };
        assert_eq!((item.track(), *from), (Track::Song(first.id), Standard));
        // Limited to the quality the user wants.
        assert_eq!(plan.bytes, guess_size(Lossless, first.duration));
    }
}
