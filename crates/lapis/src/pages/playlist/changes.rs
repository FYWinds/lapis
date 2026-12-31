//! Songs of the playlist that can no longer be played, or can be played again:
//! the notice above the list, and the dialog with what can be done about them.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, AsyncApp, Context, Div, Entity, IntoElement, Render, SharedString, Task, WeakEntity,
    Window, div, prelude::*, px,
};
use lapis_files::{FileState, Songs};
use lapis_model::{Artwork, Playability, Song, SongId, Track};
use lapis_player::queue::{Candidate, Source};
use lapis_store::{Availability, SongChange};
use lapis_ui::format::Calendar;
use lapis_ui::{ActiveTheme, Button, Cover, Dialog, IconName, Message, metrics};

use super::PlaylistPage;
use crate::data::{ahead, artwork, drive::Drive};
use crate::pages::files::two_lines;
use crate::services::services;
use crate::shell::navigator;
use crate::shell::route::Route;
use crate::text::{common, data, playlist_changes as text};
use crate::things::versions::{self, Names, Original};
use crate::{links, words};

const COVER: f32 = 44.;
/// Files whose length differs by more than this are another recording.
const SAME: Duration = Duration::from_secs(5);
/// How much of the cloud drive to load each time the dialog opens, in requests
/// for 200 files. The next time, the search continues from there.
const REQUESTS: usize = 5;

/// The line above the list. `open` shows the changes, `dismiss` hides the line.
pub fn notice(
    changes: &[SongChange],
    open: impl Fn(&mut Window, &mut App) + 'static,
    dismiss: impl Fn(&mut Window, &mut App) + 'static,
) -> Div {
    let back = (changes.iter())
        .filter(|change| change.now.is_playable())
        .count();
    let said = match (changes.len() - back, back) {
        (lost, 0) => text::lost(lost),
        (0, back) => text::back(back),
        (lost, back) => text::lost_and_back(lost, back),
    };
    let notice = Message::new(IconName::Info, said)
        .line()
        .action(
            Button::new("see-changes", common::see())
                .small()
                .on_click(move |_, window, cx| open(window, cx)),
        )
        .action(
            Button::new("dismiss-changes", common::got_it())
                .small()
                .on_click(move |_, window, cx| dismiss(window, cx)),
        );
    div()
        .px(px(metrics::GUTTER))
        .pt(px(10.))
        .pb(px(8.))
        .child(notice)
}

/// A file of the user with a song that cannot be played.
#[derive(Clone)]
struct OwnCopy {
    track: Track,
    /// Set for a file in the cloud drive.
    cloud: Option<Arc<Song>>,
}

/// What a file has to match.
struct Wanted {
    song: SongId,
    names: Names,
    duration: Duration,
}

impl Wanted {
    fn is(&self, names: &Names, duration: Duration) -> bool {
        let is_known = !self.duration.is_zero() && !duration.is_zero();
        self.names.is_same(names) && (!is_known || self.duration.abs_diff(duration) <= SAME)
    }
}

pub struct ChangesDialog {
    page: WeakEntity<PlaylistPage>,
    source: Source,
    /// Those that can no longer be played come first.
    changes: Vec<SongChange>,
    copies: HashMap<SongId, OwnCopy>,
    is_open: bool,
    looking: Task<()>,
}

impl ChangesDialog {
    pub fn new(page: &Entity<PlaylistPage>, source: Source, cx: &mut Context<Self>) -> Self {
        cx.observe(page, |this, page, cx| {
            this.changes = in_order(&page.read(cx).changes);
            // The last song was replaced.
            if this.changes.is_empty() {
                this.close(cx);
            }
            cx.notify();
        })
        .detach();
        if let Some(navigator) = navigator::installed(cx) {
            let route = Route::Playlist(page.read(cx).id);
            cx.observe(&navigator, move |this, _, cx| {
                if !navigator::is_at(route, cx) {
                    this.close(cx);
                }
            })
            .detach();
        }
        let changes = in_order(&page.read(cx).changes);
        let engine = &services(cx).engine;
        let mut copies = HashMap::new();
        let mut wanted = Vec::new();
        for change in changes.iter().filter(|change| !change.now.is_playable()) {
            let track = Track::Song(change.song);
            if engine.file_of(track).is_some() {
                copies.insert(change.song, OwnCopy { track, cloud: None });
            } else {
                wanted.push(Wanted {
                    song: change.song,
                    names: Names::from(&Original::from(change)),
                    duration: change.duration,
                });
            }
        }
        let files = engine.local().state().songs.clone();
        Self {
            page: page.downgrade(),
            source,
            changes,
            copies,
            is_open: true,
            looking: cx.spawn(async move |this, cx| look(wanted, files, &this, cx).await),
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.is_open = false;
        self.looking = Task::ready(());
        cx.notify();
    }

    fn row(
        &self,
        change: &SongChange,
        calendar: &Calendar,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = change.song;
        let song = services(cx).songs.read(cx).song(id).cloned();
        let (artwork, seed) = song.as_ref().map_or((Artwork::None, 0), |song| {
            (song.album.artwork.clone(), artwork::seed(&song.album))
        });
        let cover = artwork::cover(&artwork, seed, px(COVER), window, cx);
        let day = calendar.on_day(change.found_at);
        let is_back = change.now.is_playable();
        let when = match change.now {
            Availability::Playable => text::back_on(day),
            Availability::Blocked(why) => text::lost_on(day, words::blocked(why)),
            Availability::Missing => text::lost_on(day, data::song_gone()),
        };
        let play = |track: Track, cloud: Option<Arc<Song>>| {
            let source = self.source.clone();
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                let songs = services(cx).songs.clone();
                songs.update(cx, |songs, cx| songs.add(cloud.clone(), cx));
                let candidate = Candidate {
                    play: Some(Playability::Playable),
                    ..track.into()
                };
                links::cut_in(candidate, source.clone(), cx);
            }
        };
        let button =
            |name: &'static str, label: &'static str| Button::new((name, id.0), label).small();
        let played = match self.copies.get(&id) {
            _ if is_back => {
                let play = play(Track::Song(id), None);
                Some(button("play", common::play()).on_click(play))
            }
            Some(copy) => {
                let label = match copy.cloud {
                    Some(_) => text::play_cloud(),
                    None => text::play_file(),
                };
                let play = play(copy.track, copy.cloud.clone());
                Some(button("play", label).on_click(play))
            }
            None => None,
        };
        let find = (!is_back).then(|| {
            let (original, origin) = (Original::from(change), self.source.origin);
            button("versions", crate::text::versions::find()).on_click(move |_, _, cx| {
                versions::find(original.clone(), origin, cx);
            })
        });
        let theme = cx.theme();
        let under = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .truncate()
                    .child(SharedString::from(change.artists.clone())),
            )
            .child(div().truncate().child(when));
        div()
            .min_h(px(80.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .flex_none()
                    .when(!is_back, |cover| cover.opacity(0.45))
                    .child(Cover::new(cover, px(COVER))),
            )
            .child(two_lines(change.title.clone(), under, theme.text_body, cx))
            .children(played)
            .children(find)
    }
}

fn in_order(changes: &Rc<[SongChange]>) -> Vec<SongChange> {
    let mut changes = changes.to_vec();
    changes.sort_by_key(|change| (change.now.is_playable(), std::cmp::Reverse(change.found_at)));
    changes
}

/// Finds which of the songs a file contains, and removes it from `wanted`.
fn take(song: &Song, wanted: &mut Vec<Wanted>) -> Option<SongId> {
    let names = Names::of(song);
    let at = wanted.iter().position(|it| it.is(&names, song.duration))?;
    Some(wanted.swap_remove(at).song)
}

/// Looks for the songs in the local music and then in the cloud drive.
async fn look(
    mut wanted: Vec<Wanted>,
    files: Arc<Songs>,
    dialog: &WeakEntity<ChangesDialog>,
    cx: &mut AsyncApp,
) {
    if wanted.is_empty() {
        return;
    }
    let show = |found: HashMap<SongId, OwnCopy>, cx: &mut AsyncApp| {
        let _ = dialog.update(cx, |this, cx| {
            this.copies.extend(found);
            cx.notify();
        });
    };
    let found;
    (found, wanted) = cx
        .background_spawn(async move {
            let files = files.all().iter().filter(|it| it.state == FileState::Here);
            let found = files.filter_map(|file| {
                let track = Track::File(file.id);
                let song = take(&file.song(), &mut wanted)?;
                Some((song, OwnCopy { track, cloud: None }))
            });
            (found.collect(), wanted)
        })
        .await;
    show(found, cx);
    let drive = cx.update(|cx| services(cx).drive.clone());
    let mut seen = 0;
    for asked in 0.. {
        let (files, is_whole) = drive.read_with(cx, |drive, _| {
            let new = drive.files().get(seen..).unwrap_or_default();
            (new.to_vec(), drive.is_whole())
        });
        seen += files.len();
        let found;
        (found, wanted) = cx
            .background_spawn(async move {
                let found = files.iter().filter_map(|file| {
                    let song = take(&file.song, &mut wanted)?;
                    let track = Track::Song(file.song.id);
                    let cloud = Some(Arc::new(file.song.clone()));
                    Some((song, OwnCopy { track, cloud }))
                });
                (found.collect(), wanted)
            })
            .await;
        show(found, cx);
        let is_over = wanted.is_empty() || is_whole || asked == REQUESTS;
        if is_over || !ahead::has_room(true, cx).await {
            return;
        }
        if let Err(error) = drive.update(cx, Drive::load_more).await {
            return log::warn!("cannot look for songs in the cloud drive: {error}");
        }
    }
}

impl Render for ChangesDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let calendar = Calendar::now();
        let rows: Vec<_> = (self.changes.iter())
            .map(|change| self.row(change, &calendar, window, cx))
            .collect();
        let is_open = self.is_open && self.page.upgrade().is_some();
        Dialog::new("song-changes", is_open)
            .title(text::title())
            .width(px(600.))
            .child(div().flex().flex_col().children(rows))
            .on_close({
                let this = cx.entity();
                move |_, cx| this.update(cx, |this, cx| this.close(cx))
            })
    }
}
