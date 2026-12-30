//! Downloaded files and downloads in progress.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, IntoElement, SharedString, Task,
    Window, div, prelude::*, px,
};
use lapis_files::{DownloadId, FailureKind, Item, MoveState, Space};
use lapis_model::Track;
use lapis_store::Opened;
use lapis_ui::format::{length, size, thousands};
use lapis_ui::{
    ActiveTheme, Button, DropdownMenu, FindField, Icon, IconName, InputState, ListHeader, Menu,
    MenuItem, Message, PageScroll, ProgressBar, Tabs, TrackColumn, metrics, tipped,
};

use super::groups;
use super::halves::{Elsewhere, View};
use super::list::DOWNLOADED;
use super::rows::{DownloadKind, delete_downloads};
use super::shelf::{Renewed, Shelf, shelf};
use super::transfers::{DownloadCarrier, Transfers, choose_folder};
use super::upgrade::upgrade_downloads;
use super::{
    Meter, PlaceButton, disk_of, download_folder, name_of, shown, tags_button, upgrade_button,
};
use crate::app::outside::open_folder;
use crate::pages::common::come;
use crate::pages::listing::{pick_button, play_button, shuffle_button};
use crate::playing::playback::Turned;
use crate::search;
use crate::services::services;
use crate::settings::{self, Section};
use crate::shell::navigator;
use crate::shell::route::Route;
use crate::song_list::{BatchAct, ListSpec, Moves, SongList, Sorting, TakingOut, TakingOutRun};
use crate::text::{common, files_downloads};
use crate::things::song_actions::Pick;

/// Below this much free space, the meter warns the user.
const LOW: u64 = 1024 * 1024 * 1024;
const TICK: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Songs,
    Episodes,
}

pub struct Downloads {
    scroll: PageScroll,
    shelf: Entity<Shelf>,
    songs: Entity<SongList>,
    episodes: Entity<SongList>,
    transfers: Entity<Transfers>,
    tab: Tab,
    turned: Option<Instant>,
    pub find: Entity<InputState>,
    pub elsewhere: Entity<Elsewhere>,
    /// The measured folder, which may no longer be the current one, and its disk
    /// space. `Err` if the disk is not available.
    space: Option<(PathBuf, Result<Space, ()>)>,
    /// The folder of the latest measurement, finished or not.
    measured: PathBuf,
    measuring: Task<()>,
    /// Existing files are being moved to the current folder.
    is_moving: bool,
    ticking: Option<Task<()>>,
    is_shown: bool,
}

fn spec(tab: Tab) -> ListSpec {
    let source = groups::downloads_source();
    let mut spec = ListSpec::new(source.clone());
    spec.kind = Some(Rc::new(DownloadKind { source }));
    spec.taking_out = Some(TakingOut {
        icon: IconName::Trash,
        label: files_downloads::delete(),
        short: common::delete(),
        is_harmless: false,
        run: TakingOutRun::Asks(Rc::new(|picks: Vec<Pick>, cx| {
            let files = DownloadKind::files(&picks, cx);
            delete_downloads(files, cx);
        })),
    });
    match tab {
        Tab::Songs => {
            spec.columns = DOWNLOADED.columns();
            spec.labels = vec![
                DOWNLOADED.label(),
                (TrackColumn::Format, common::quality().into()),
            ];
            spec.batch = vec![BatchAct::Play, BatchAct::Next, BatchAct::Keep];
        }
        Tab::Episodes => {
            spec.columns = Rc::new(|width, _| {
                use TrackColumn::*;
                let mut columns = vec![Index, Cover, Title, Album];
                if width >= px(880.) {
                    columns.push(Added);
                }
                if width >= px(560.) {
                    columns.push(Size);
                }
                columns.push(Duration);
                columns
            });
            spec.labels = vec![
                (TrackColumn::Title, common::episode().into()),
                (TrackColumn::Album, common::podcast().into()),
                DOWNLOADED.label(),
            ];
            spec.batch = vec![BatchAct::Play, BatchAct::Next];
            spec.noun = crate::things::song_actions::Noun::Episodes;
        }
    }
    spec
}

impl Downloads {
    pub fn new(scroll: PageScroll, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let shelf = shelf(cx);
        let (songs, episodes) = {
            let shelf = shelf.read(cx);
            (shelf.downloaded().clone(), shelf.episodes().clone())
        };
        let mut list = |entries, tab| {
            let list = cx.new(|cx| SongList::new(entries, spec(tab), scroll.clone(), cx));
            cx.observe(&list, |_, _, cx| cx.notify()).detach();
            list
        };
        let (songs, episodes) = (list(songs, Tab::Songs), list(episodes, Tab::Episodes));
        cx.observe(&shelf, |this, _, cx| this.changed(cx)).detach();
        cx.subscribe(&shelf, Self::renewed).detach();
        let (playback, network) = {
            let services = services(cx);
            (services.playback.clone(), services.network.clone())
        };
        cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify())
            .detach();
        cx.observe(&network, |this, _, cx| this.changed(cx))
            .detach();
        let find = cx.new(|cx| InputState::new(window, cx).placeholder(files_downloads::find()));
        cx.observe(&find, |this, find, cx| {
            let Some(words) = search::typed(find.read(cx)) else {
                return;
            };
            for list in [&this.songs, &this.episodes] {
                list.update(cx, |list, cx| list.look_for(words.clone(), cx));
            }
            let entries = this.shelf.read(cx).songs().clone();
            (this.elsewhere).update(cx, |it, cx| it.look(words, entries, cx));
            cx.notify();
        })
        .detach();
        let transfers = cx.new(|cx| Transfers::new(DownloadCarrier, cx));
        cx.observe(&transfers, |_, _, cx| cx.notify()).detach();
        let mut this = Self {
            scroll,
            shelf,
            songs,
            episodes,
            transfers,
            tab: Tab::Songs,
            turned: None,
            find,
            elsewhere: cx.new(|_| Elsewhere::new(common::local_music())),
            space: None,
            measured: PathBuf::new(),
            measuring: Task::ready(()),
            is_moving: false,
            ticking: None,
            is_shown: false,
        };
        this.measure(cx);
        this
    }

    /// Handles changes to the downloads or the network state.
    fn changed(&mut self, cx: &mut Context<Self>) {
        self.transfers.update(cx, |it, cx| it.renew(cx));
        let state = self.shelf.read(cx).downloads().clone();
        if state.folder != self.measured {
            self.measure(cx);
        }
        let is_moving = (state.moving.as_ref()).is_some_and(|it| it.state == MoveState::Running);
        if std::mem::replace(&mut self.is_moving, is_moving) && !is_moving {
            self.measure(cx);
        }
        cx.notify();
    }

    fn renewed(&mut self, shelf: Entity<Shelf>, event: &Renewed, cx: &mut Context<Self>) {
        if !matches!(event, Renewed::Downloads) {
            return;
        }
        let (songs, episodes) = {
            let shelf = shelf.read(cx);
            (shelf.downloaded().clone(), shelf.episodes().clone())
        };
        self.songs
            .update(cx, |list, cx| list.renew(songs, Moves::Slide, cx));
        self.episodes
            .update(cx, |list, cx| list.renew(episodes, Moves::Slide, cx));
        self.measure(cx);
    }

    /// Queries the disk space of the download folder.
    fn measure(&mut self, cx: &mut Context<Self>) {
        let folder = self.shelf.read(cx).downloads().folder.clone();
        self.measured = folder.clone();
        let answer = services(cx).engine.downloads().space();
        self.measuring = cx.spawn(async move |this, cx| {
            let space = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.space = Some((folder, space.map_err(|_| ())));
                cx.notify();
            });
        });
    }

    pub fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if shown && !self.is_shown {
            // The folder may have been changed outside the app since.
            services(cx).engine.downloads().check_files();
            self.measure(cx);
        }
        self.is_shown = shown;
        for (list, tab) in [(&self.songs, Tab::Songs), (&self.episodes, Tab::Episodes)] {
            let is_listed = shown && self.tab == tab;
            list.update(cx, |list, cx| list.set_shown(is_listed, cx));
        }
    }

    fn turn_to(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab == tab {
            return;
        }
        self.tab = tab;
        self.turned = Some(Instant::now());
        self.set_shown(self.is_shown, cx);
        cx.notify();
    }

    pub fn list(&self) -> &Entity<SongList> {
        match self.tab {
            Tab::Songs => &self.songs,
            Tab::Episodes => &self.episodes,
        }
    }

    pub fn show_playing(&mut self, cx: &mut Context<Self>) {
        let track = services(cx).playback.read(cx).track();
        let is_episode = matches!(track, Some(Track::Episode(_)));
        let tab = if is_episode {
            Tab::Episodes
        } else {
            Tab::Songs
        };
        self.turn_to(tab, cx);
        self.list().read(cx).show_playing(cx);
    }

    pub fn show_track(&mut self, track: Track, window: &mut Window, cx: &mut Context<Self>) {
        let tab = match track {
            Track::Episode(_) => Tab::Episodes,
            _ => Tab::Songs,
        };
        self.turn_to(tab, cx);
        self.find
            .update(cx, |find, cx| find.set_value("", window, cx));
        self.list()
            .update(cx, |list, cx| list.show_track(track, cx));
    }

    /// Sorts by size, largest first, to help find files to delete.
    fn by_size(&mut self, cx: &mut Context<Self>) {
        let largest = Sorting {
            by: TrackColumn::Size,
            from_end: true,
        };
        self.list()
            .update(cx, |list, cx| list.put_in_order(Some(largest), cx));
        cx.notify();
    }

    fn folder_menu(this: &Entity<Self>, cx: &App) -> Menu {
        let folder = this.read(cx).shelf.read(cx).downloads().folder.clone();
        let largest = this.clone();
        Menu::new()
            .item(
                MenuItem::new(common::show_in_folder())
                    .icon(IconName::FolderOpen)
                    .on_select(move |_, cx| open_folder(folder.clone(), cx)),
            )
            .item(
                MenuItem::new(files_downloads::change_folder())
                    .icon(IconName::Folder)
                    .on_select(|_, cx| choose_folder(cx)),
            )
            .separator()
            .item(
                MenuItem::new(common::largest_first())
                    .icon(IconName::ArrowUpDown)
                    .on_select(move |_, cx| largest.update(cx, |this, cx| this.by_size(cx))),
            )
            .item(
                MenuItem::new(files_downloads::settings())
                    .icon(IconName::Settings)
                    .on_select(|_, cx| settings::open_at(Section::Storage, "", cx)),
            )
    }

    // Rendering.

    fn meter(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (disk, space) = self.space.as_ref()?;
        let space = space.ok()?;
        let state = self.shelf.read(cx).downloads().clone();
        let is_full = (state.stopped.as_ref()).is_some_and(|it| it.kind == FailureKind::DiskFull);
        let is_low = is_full || space.free < LOW;
        let total = space.total.max(1) as f64;
        let taken = space.total.saturating_sub(space.free);
        let (disk, free) = (disk_of(disk), size(space.free));
        let room = if is_low {
            files_downloads::low_room(disk, free)
        } else {
            files_downloads::room(disk, free)
        };
        let folder = state.folder.clone();
        let this = cx.entity();
        let place = DropdownMenu::new(
            "download-folder",
            PlaceButton::new("folder", IconName::Folder, name_of(&folder)).opens(),
            move |_, cx| Self::folder_menu(&this, cx),
        );
        let meter = Meter {
            big: size(space.used).into(),
            small: room.into(),
            used: (space.used as f64 / total) as f32,
            other: (taken.saturating_sub(space.used) as f64 / total) as f32,
            low: is_low.then_some(false),
            action: Some(tipped("folder-path", shown(&folder), place).into_any_element()),
        };
        Some(meter.draw(window, cx).into_any_element())
    }

    fn header(&self, bare: bool, window: &Window, cx: &mut Context<Self>) -> ListHeader {
        let header = ListHeader::new("header", &self.scroll, files_downloads::title()).other(
            common::local_music(),
            true,
            None,
            |_, _, cx| navigator::go(Route::Local, cx),
        );
        if bare {
            return header;
        }
        let state = self.shelf.read(cx).downloads().clone();
        let mut header = header;
        if state.loaded {
            let (songs, episodes) = {
                let shelf = self.shelf.read(cx);
                (shelf.downloaded().len(), shelf.episodes().len())
            };
            header = header.fact(files_downloads::songs(songs));
            if songs > 0 {
                header = header.fact(length(self.songs.read(cx).known().length));
            }
            if episodes > 0 {
                header = header.fact(files_downloads::episodes(episodes));
            }
        } else {
            let bar = lapis_ui::Skeleton::new().w(px(160.)).h(px(10.));
            header = header.line(bar.rounded_full());
        }
        let list = self.list().read(cx);
        let (is_empty, is_silent) = (list.is_empty(), list.known().blocked == list.len());
        let list = Some(self.list());
        let has_tagged = state.files().iter().any(|file| file.takes_tags());
        let header = header
            .action(play_button(list, cx).disabled(is_silent))
            .action(shuffle_button(list, cx).disabled(is_silent))
            .action(
                pick_button(cx.listener(|this, _, _, cx| {
                    this.list().update(cx, SongList::toggle_picking);
                }))
                .disabled(is_empty),
            )
            .action(upgrade_button(upgrade_downloads).disabled(is_empty))
            .action(tags_button().disabled(!has_tagged));
        match self.meter(window, cx) {
            Some(meter) => header.aside(meter),
            None => header,
        }
    }

    fn tabs(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (songs, episodes) = {
            let shelf = self.shelf.read(cx);
            (shelf.downloaded().len(), shelf.episodes().len())
        };
        let mut row = Tabs::new("tabs", self.tab)
            .items([
                (Tab::Songs, common::song()),
                (Tab::Episodes, common::podcast()),
            ])
            .divider(true);
        if songs > 0 {
            row = row.count(Tab::Songs, thousands(songs));
        }
        if episodes > 0 {
            row = row.count(Tab::Episodes, thousands(episodes));
        }
        let this = cx.entity();
        row.on_change(move |tab, _, cx| {
            this.update(cx, |this, cx| this.turn_to(tab, cx));
        })
        .tools(FindField::new("find", &self.find))
    }

    /// Schedules a redraw to refresh the move progress. Called from rendering,
    /// so nothing runs while the page is hidden.
    fn keep_time(&mut self, cx: &mut Context<Self>) {
        if self.is_moving && self.ticking.is_none() {
            self.ticking = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(TICK).await;
                let _ = this.update(cx, |this, cx| {
                    // This runs inside the task itself, so detach it instead of
                    // dropping it.
                    this.ticking.take().into_iter().for_each(Task::detach);
                    cx.notify();
                });
            }));
        }
    }

    /// A notice about files that are in a previous folder or are being moved.
    fn left_behind(&self, narrow: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.shelf.read(cx).downloads().clone();
        let small = |id: &'static str, label: &'static str| Button::new(id, label).small();
        let downloads = |act: fn(&lapis_files::Downloads)| {
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| act(services(cx).engine.downloads())
        };
        let mut bar = None;
        let mut acts: Vec<Button> = Vec::new();
        let (title, about): (String, Option<SharedString>) = match &state.moving {
            None => {
                let files: Vec<DownloadId> = state.elsewhere();
                if files.is_empty() {
                    return None;
                }
                let count = thousands(files.len());
                let label = files_downloads::left_behind_move();
                acts.push(small("take-along", label).on_click(move |_, _, cx| {
                    (services(cx).engine.downloads()).move_files(files.clone());
                }));
                (
                    files_downloads::left_behind(count),
                    Some(files_downloads::left_behind_hint().into()),
                )
            }
            Some(moving) => {
                let progress = services(cx).engine.downloads().move_progress();
                let of = format!("{} / {}", size(progress.done), size(progress.size));
                let part = progress.done as f32 / progress.size.max(1) as f32;
                match &moving.state {
                    MoveState::Running => {
                        bar = Some((part, false));
                        acts.push(
                            small("pause-move", common::pause())
                                .on_click(downloads(|it| it.pause_move())),
                        );
                        acts.push(
                            small("cancel-move", files_downloads::stop_moving())
                                .on_click(downloads(|it| it.cancel_move())),
                        );
                        let left = thousands(moving.left);
                        (files_downloads::moving(left), Some(of.into()))
                    }
                    MoveState::Paused => {
                        bar = Some((part, true));
                        acts.push(
                            small("resume-move", common::resume())
                                .on_click(downloads(|it| it.resume_move())),
                        );
                        acts.push(
                            small("cancel-move", files_downloads::stop_moving())
                                .on_click(downloads(|it| it.cancel_move())),
                        );
                        let left = thousands(moving.left);
                        (files_downloads::move_paused(left), Some(of.into()))
                    }
                    MoveState::Stopped(failure) => {
                        acts.push(
                            small("retry-move", common::retry())
                                .on_click(downloads(|it| it.resume_move())),
                        );
                        acts.push(
                            small("cancel-move", files_downloads::stop_moving())
                                .on_click(downloads(|it| it.cancel_move())),
                        );
                        (
                            files_downloads::move_stopped(moving.left),
                            Some(download_folder::trouble(failure).into()),
                        )
                    }
                    MoveState::Done => {
                        let (_, failure) = moving.failed.first()?;
                        let files: Vec<DownloadId> =
                            moving.failed.iter().map(|(id, _)| *id).collect();
                        acts.push(small("retry-move", common::retry()).on_click(
                            move |_, _, cx| {
                                (services(cx).engine.downloads()).move_files(files.clone());
                            },
                        ));
                        acts.push(
                            small("end-move", common::got_it())
                                .on_click(downloads(|it| it.cancel_move())),
                        );
                        (
                            files_downloads::move_failed(moving.failed.len()),
                            Some(download_folder::trouble(failure).into()),
                        )
                    }
                }
            }
        };
        let theme = cx.theme();
        let bar = bar.map(|(part, quiet)| {
            div()
                .min_w(px(60.))
                .w(px(if narrow { 90. } else { 200. }))
                .child(ProgressBar::new("move-progress", part).quiet(quiet))
        });
        Some(
            div()
                .mx(px(metrics::GUTTER))
                .mb(px(14.))
                .min_h(px(52.))
                .py(px(8.))
                .pl(px(16.))
                .pr(px(12.))
                .flex()
                .items_center()
                .gap(px(12.))
                .rounded(theme.radius_lg)
                .bg(theme.ink(0.04))
                .child(
                    Icon::new(IconName::FolderOpen)
                        .size(px(16.))
                        .color(theme.text_secondary),
                )
                .child(super::two_lines(
                    title,
                    about.unwrap_or_default(),
                    theme.text_body,
                    cx,
                ))
                .children(bar)
                .child(div().flex_none().flex().gap(px(6.)).children(acts))
                .into_any_element(),
        )
    }

    fn content(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = self.shelf.read(cx).downloads().clone();
        if !state.loaded {
            return DOWNLOADED.pending(&self.scroll);
        }
        let list = self.list().clone();
        if list.read(cx).is_empty() {
            let is_coming = |job: &Arc<lapis_files::Job>| {
                matches!(*job.item, Item::Episode(_)) == (self.tab == Tab::Episodes)
            };
            let is_coming = state.jobs.iter().any(is_coming);
            let message = match self.tab {
                Tab::Songs => Message::new(IconName::Download, files_downloads::no_songs()).text(
                    if is_coming {
                        files_downloads::come_here()
                    } else {
                        files_downloads::no_songs_hint()
                    },
                ),
                Tab::Episodes => Message::new(IconName::Podcast, files_downloads::no_episodes())
                    .text(if is_coming {
                        files_downloads::come_here()
                    } else {
                        files_downloads::no_episodes_hint()
                    }),
            };
            return message.into_any_element();
        }
        let elsewhere = (self.tab == Tab::Songs).then(|| self.elsewhere.clone());
        div().children(elsewhere).child(list).into_any_element()
    }

    pub fn view(
        &mut self,
        moved: Option<Instant>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> View {
        let state = self.shelf.read(cx).downloads().clone();
        let has_files = !state.files().is_empty();
        let is_gone = (self.space.as_ref()).is_some_and(|(_, space)| space.is_err())
            || (state.stopped.as_ref()).is_some_and(|it| it.kind == FailureKind::NoFolder);
        let still_plays = state.files().iter().any(|file| !file.missing);
        let whole = if state.loaded && is_gone && !still_plays {
            let folder = shown(&state.folder);
            Some(
                Message::new(IconName::FolderSearch, files_downloads::no_folder())
                    .text(files_downloads::no_folder_text(folder))
                    .action(
                        Button::new("retry", common::retry())
                            .icon(IconName::RotateCw)
                            .on_click(cx.listener(|this, _, _, cx| {
                                let downloads = services(cx).engine.downloads();
                                downloads.check_files();
                                downloads.retry_all();
                                this.measure(cx);
                            })),
                    )
                    .action(
                        Button::new("choose", common::other_folder())
                            .icon(IconName::Folder)
                            .on_click(|_, _, cx| choose_folder(cx)),
                    ),
            )
        } else if state.loaded
            && !has_files
            && state.jobs.is_empty()
            && self.transfers.read(cx).is_empty()
        {
            Some(if state.opened == Opened::AsLeft {
                Message::new(IconName::Download, files_downloads::nothing_yet())
                    .text(files_downloads::nothing_yet_text())
                    .action(
                        Button::new("liked", files_downloads::nothing_yet_to_liked())
                            .icon(IconName::Heart)
                            .on_click(|_, _, cx| navigator::go(Route::Liked, cx)),
                    )
            } else {
                let folder = state.folder.clone();
                Message::new(IconName::TriangleAlert, files_downloads::no_records())
                    .text(files_downloads::no_records_text())
                    .action(
                        Button::new("open", files_downloads::no_records_open())
                            .icon(IconName::FolderOpen)
                            .on_click(move |_, _, cx| open_folder(folder.clone(), cx)),
                    )
            })
        } else {
            None
        };
        if let Some(message) = whole {
            let body = div().child(message.below(px(96.)));
            return View {
                header: self.header(true, window, cx),
                body: come(body, moved, window, cx),
                guide: None,
                above: Vec::new(),
            };
        }
        self.keep_time(cx);
        let narrow = ListHeader::is_narrow(window, cx);
        let header = self.header(false, window, cx);
        let content = come(div().child(self.content(cx)), self.turned, window, cx);
        let body = div()
            .children(self.left_behind(narrow, cx))
            .child(self.transfers.clone())
            .child(
                div()
                    .px(px(metrics::GUTTER))
                    .pb(px(8.))
                    .child(self.tabs(cx)),
            )
            .child(content);
        let list = self.list().clone();
        let is_listed = state.loaded && !list.read(cx).is_empty();
        View {
            header,
            body: come(body, moved, window, cx),
            guide: is_listed.then(|| list.read(cx).guide(cx)),
            above: SongList::above(&list, window, cx),
        }
    }
}
