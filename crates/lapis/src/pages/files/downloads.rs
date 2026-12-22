//! What was downloaded, and what is on its way.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, EventEmitter, IntoElement,
    SharedString, Task, Window, div, prelude::*, px,
};
use lapis_files::{DownloadId, Failure, FailureKind, Item, MoveState, Space};
use lapis_model::Playability;
use lapis_store::Opened;
use lapis_ui::format::{length, size, thousands};
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, DropdownMenu, FindField, Icon, IconButton, IconName,
    InputState, ListHeader, Menu, MenuItem, Message, PageScroll, ProgressBar, Tabs, TrackColumn,
    metrics, tipped,
};

use super::groups::{self, DOWNLOADS, LOCAL};
use super::halves::Cross;
use super::local::{Half, file_columns, found_elsewhere, pending};
use super::rows::{DownloadKind, delete_downloads};
use super::shelf::{Renewed, Shelf, shelf};
use super::transfers::{DownloadCarrier, Transfers, choose_folder};
use super::{Meter, PlaceButton, coming, disk_of, name_of, shown};
use crate::navigator;
use crate::outside::open_folder;
use crate::playback::Turned;
use crate::route::Route;
use crate::services::services;
use crate::settings::{self, Section};
use crate::song_actions::Pick;
use crate::song_list::{
    BatchAct, ListSpec, SongList, Sorting, TakingOut, TakingOutRun, count_found,
};

/// With less room than this one should look for another folder.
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
    elsewhere: usize,
    counting: Task<()>,
    /// `Err`: the disk is not there.
    /// Of a folder, which may not be the one it is by now.
    space: Option<(PathBuf, Result<Space, ()>)>,
    /// The folder that was asked about last.
    measured: PathBuf,
    measuring: Task<()>,
    /// Asks how far the files are that are taken along.
    moving: Option<Task<()>>,
    is_shown: bool,
}

impl EventEmitter<Cross> for Downloads {}

fn spec(tab: Tab) -> ListSpec {
    let source = groups::source(DOWNLOADS);
    let mut spec = ListSpec::new(source.clone());
    spec.kind = Some(Rc::new(DownloadKind { source }));
    spec.taking_out = Some(TakingOut {
        icon: IconName::Trash,
        label: "删除…",
        short: "删除",
        run: TakingOutRun::Asks(Rc::new(|picks: Vec<Pick>, cx| {
            let files = DownloadKind::files(&picks, cx);
            delete_downloads(files, cx);
        })),
    });
    match tab {
        Tab::Songs => {
            spec.columns = file_columns(960.);
            spec.labels = vec![
                (TrackColumn::Added, "下载时间".into()),
                (TrackColumn::Format, "音质".into()),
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
                (TrackColumn::Title, "节目".into()),
                (TrackColumn::Album, "播客".into()),
                (TrackColumn::Added, "下载时间".into()),
            ];
            spec.batch = vec![BatchAct::Play, BatchAct::Next];
            spec.noun = ("节目", "期");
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
        let find = cx.new(|cx| InputState::new(window, cx).placeholder("在下载里找"));
        cx.observe(&find, |this, find, cx| {
            let words = find.read(cx).value();
            for list in [&this.songs, &this.episodes] {
                list.update(cx, |list, cx| list.look_for(words.clone(), cx));
            }
            this.count_elsewhere(words, cx);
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
            elsewhere: 0,
            counting: Task::ready(()),
            space: None,
            measured: PathBuf::new(),
            measuring: Task::ready(()),
            moving: None,
            is_shown: false,
        };
        this.measure(cx);
        this
    }

    /// The jobs are other ones, or stand otherwise.
    fn changed(&mut self, cx: &mut Context<Self>) {
        self.transfers.update(cx, |it, cx| it.renew(cx));
        let state = self.shelf.read(cx).downloads().clone();
        if state.folder != self.measured {
            self.measure(cx);
        }
        let is_moving = (state.moving.as_ref()).is_some_and(|it| it.state == MoveState::Running);
        if !is_moving {
            if self.moving.take().is_some() {
                self.measure(cx);
            }
        } else if self.moving.is_none() {
            self.moving = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(TICK).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            }));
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
            .update(cx, |list, cx| list.renew(songs, true, cx));
        self.episodes
            .update(cx, |list, cx| list.renew(episodes, true, cx));
        self.measure(cx);
    }

    /// Asks how much room there is.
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

    fn count_elsewhere(&mut self, words: SharedString, cx: &mut Context<Self>) {
        self.elsewhere = 0;
        if words.trim().is_empty() {
            self.counting = Task::ready(());
            return;
        }
        let entries = self.shelf.read(cx).songs().clone();
        let work = cx.background_spawn(async move { count_found(&entries, &words) });
        self.counting = cx.spawn(async move |this, cx| {
            let found = work.await;
            let _ = this.update(cx, |this, cx| {
                this.elsewhere = found;
                cx.notify();
            });
        });
    }

    pub fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if shown && !self.is_shown {
            // Somebody may have been in the folder since.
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

    fn list(&self) -> &Entity<SongList> {
        match self.tab {
            Tab::Songs => &self.songs,
            Tab::Episodes => &self.episodes,
        }
    }

    pub fn show_playing(&mut self, cx: &mut Context<Self>) {
        let track = services(cx).playback.read(cx).track();
        let is_episode = matches!(track, Some(lapis_model::Track::Episode(_)));
        let tab = if is_episode {
            Tab::Episodes
        } else {
            Tab::Songs
        };
        self.turn_to(tab, cx);
        self.list().read(cx).show_playing(cx);
    }

    pub fn play_all(&self, cx: &mut Context<Self>) {
        self.list().update(cx, |list, cx| list.play_all(cx));
    }

    pub fn is_playing(&self, cx: &App) -> bool {
        groups::playing(&groups::source(DOWNLOADS), cx) == Some(true)
    }

    /// The largest first, to see what one could do without.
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
                MenuItem::new("在资源管理器里打开")
                    .icon(IconName::FolderOpen)
                    .on_select(move |_, cx| open_folder(folder.clone(), cx)),
            )
            .item(
                MenuItem::new("换个下载文件夹…")
                    .icon(IconName::Folder)
                    .on_select(|_, cx| choose_folder(cx)),
            )
            .separator()
            .item(
                MenuItem::new("从大到小看")
                    .icon(IconName::ArrowUpDown)
                    .on_select(move |_, cx| largest.update(cx, |this, cx| this.by_size(cx))),
            )
            .item(
                MenuItem::new("下载设置")
                    .icon(IconName::Settings)
                    .on_select(|_, cx| settings::open_at(Section::Storage, "", cx)),
            )
    }

    // Drawing.

    fn meter(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (disk, space) = self.space.as_ref()?;
        let space = space.ok()?;
        let state = self.shelf.read(cx).downloads().clone();
        let is_full = (state.stopped.as_ref()).is_some_and(|it| it.kind == FailureKind::DiskFull);
        let is_low = is_full || space.free < LOW;
        let total = space.total.max(1) as f64;
        let taken = space.total.saturating_sub(space.free);
        let left = if is_low { "只剩" } else { "还剩" };
        let folder = state.folder.clone();
        let this = cx.entity();
        let place = DropdownMenu::new(
            "download-folder",
            PlaceButton::new("folder", IconName::Folder, name_of(&folder)).opens(),
            move |_, cx| Self::folder_menu(&this, cx),
        );
        let meter = Meter {
            big: size(space.used).into(),
            small: format!("{}{left} {}", disk_of(disk), size(space.free)).into(),
            used: (space.used as f64 / total) as f32,
            other: (taken.saturating_sub(space.used) as f64 / total) as f32,
            low: is_low.then_some(false),
            action: Some(tipped("folder-path", shown(&folder), place).into_any_element()),
        };
        Some(meter.draw(window, cx).into_any_element())
    }

    fn header(&self, bare: bool, window: &Window, cx: &mut Context<Self>) -> ListHeader {
        let header = ListHeader::new("header", &self.scroll, DOWNLOADS).other(
            LOCAL,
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
            header = header.fact(format!("{} 首歌", thousands(songs)));
            let time: Duration = (self.shelf.read(cx).downloaded().iter())
                .filter_map(|entry| Some(entry.song.as_ref()?.duration))
                .sum();
            if songs > 0 {
                header = header.fact(length(time));
            }
            if episodes > 0 {
                header = header.fact(format!("{} 期播客", thousands(episodes)));
            }
        } else {
            let bar = lapis_ui::Skeleton::new().w(px(160.)).h(px(10.));
            header = header.line(bar.rounded_full());
        }
        let is_silent = !self
            .list()
            .read(cx)
            .songs(cx)
            .any(|song| song.access.play == Playability::Playable);
        let (label, icon) = if self.is_playing(cx) {
            ("暂停", IconName::PauseFilled)
        } else {
            ("播放全部", IconName::PlayFilled)
        };
        let header = header
            .action(
                Button::new("play-all", label)
                    .icon(icon)
                    .variant(ButtonVariant::Primary)
                    .min_width(px(102.))
                    .disabled(is_silent)
                    .on_click(cx.listener(|this, _, _, cx| this.play_all(cx))),
            )
            .action(
                Button::new("shuffle-all", "随机播放")
                    .icon(IconName::Shuffle)
                    .disabled(is_silent)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.list().update(cx, |list, cx| list.play_shuffled(cx));
                    })),
            )
            .action(
                IconButton::new("pick", IconName::ListChecks)
                    .tooltip("多选")
                    .disabled(self.list().read(cx).is_empty())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.list().update(cx, |list, cx| {
                            if list.is_picking() {
                                list.drop_picks(cx);
                            } else {
                                list.start_picking(cx);
                            }
                        });
                    })),
            );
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
        let selected = usize::from(self.tab == Tab::Episodes);
        let mut row = Tabs::new("tabs", selected)
            .items(["歌曲", "播客"])
            .divider(true);
        if songs > 0 {
            row = row.count(0, thousands(songs));
        }
        if episodes > 0 {
            row = row.count(1, thousands(episodes));
        }
        let this = cx.entity();
        row.on_change(move |index, _, cx| {
            let tab = [Tab::Songs, Tab::Episodes][index];
            this.update(cx, |this, cx| this.turn_to(tab, cx));
        })
        .tools(FindField::new("find", &self.find))
    }

    /// Files that are in a folder of before, and those on their way here.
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
                acts.push(small("take-along", "搬过来").on_click(move |_, _, cx| {
                    (services(cx).engine.downloads()).move_files(files.clone());
                }));
                (
                    format!("有 {count} 个文件还在以前的下载文件夹里"),
                    Some("照样能放，也可以搬到现在的文件夹".into()),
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
                            small("pause-move", "暂停").on_click(downloads(|it| it.pause_move())),
                        );
                        acts.push(
                            small("cancel-move", "不搬了")
                                .on_click(downloads(|it| it.cancel_move())),
                        );
                        let left = thousands(moving.left);
                        (format!("正在搬过来，还有 {left} 个文件"), Some(of.into()))
                    }
                    MoveState::Paused => {
                        bar = Some((part, true));
                        acts.push(
                            small("resume-move", "继续").on_click(downloads(|it| it.resume_move())),
                        );
                        acts.push(
                            small("cancel-move", "不搬了")
                                .on_click(downloads(|it| it.cancel_move())),
                        );
                        let left = thousands(moving.left);
                        (format!("先不搬了，还有 {left} 个文件"), Some(of.into()))
                    }
                    MoveState::Stopped(failure) => {
                        acts.push(
                            small("retry-move", "重试").on_click(downloads(|it| it.resume_move())),
                        );
                        acts.push(
                            small("cancel-move", "不搬了")
                                .on_click(downloads(|it| it.cancel_move())),
                        );
                        (
                            format!("还有 {} 个文件没搬过来", thousands(moving.left)),
                            Some(move_trouble(failure, &disk_of(&state.folder))),
                        )
                    }
                    MoveState::Done => {
                        let (_, failure) = moving.failed.first()?;
                        let files: Vec<DownloadId> =
                            moving.failed.iter().map(|(id, _)| *id).collect();
                        acts.push(small("retry-move", "重试").on_click(move |_, _, cx| {
                            (services(cx).engine.downloads()).move_files(files.clone());
                        }));
                        acts.push(
                            small("end-move", "知道了").on_click(downloads(|it| it.cancel_move())),
                        );
                        (
                            format!("有 {} 个文件没搬过来", thousands(moving.failed.len())),
                            Some(move_trouble(failure, &disk_of(&state.folder))),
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
            return pending(&self.scroll, 960., "下载时间");
        }
        let list = self.list().clone();
        if list.read(cx).is_empty() {
            let is_coming = |job: &Arc<lapis_files::Job>| {
                matches!(*job.item, Item::Episode(_)) == (self.tab == Tab::Episodes)
            };
            let is_coming = state.jobs.iter().any(is_coming);
            let message = match self.tab {
                Tab::Songs => {
                    Message::new(IconName::Download, "还没有下载好的歌").text(if is_coming {
                        "下载完的会出现在这里"
                    } else {
                        "在歌曲的菜单里选「下载」"
                    })
                }
                Tab::Episodes => {
                    Message::new(IconName::Podcast, "没有下载过播客").text(if is_coming {
                        "下载完的会出现在这里"
                    } else {
                        "在节目的菜单里选「下载」"
                    })
                }
            };
            return message.into_any_element();
        }
        let elsewhere = (self.tab == Tab::Songs).then(|| {
            let words = self.find.read(cx).value();
            let open = cx.listener(move |_, _: &ClickEvent, _, cx| {
                cx.emit(Cross(words.clone()));
            });
            found_elsewhere(LOCAL, self.elsewhere, open, cx)
        });
        div()
            .children(elsewhere.flatten())
            .child(list)
            .into_any_element()
    }

    pub fn view(
        &mut self,
        moved: Option<Instant>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Half {
        let state = self.shelf.read(cx).downloads().clone();
        let has_files = !state.files().is_empty();
        let is_gone = (self.space.as_ref()).is_some_and(|(_, space)| space.is_err())
            || (state.stopped.as_ref()).is_some_and(|it| it.kind == FailureKind::NoFolder);
        let still_plays = state.files().iter().any(|file| !file.missing);
        let whole = if state.loaded && is_gone && !still_plays {
            let folder = shown(&state.folder);
            Some(
                Message::new(IconName::FolderSearch, "下载文件夹打不开")
                    .text(format!("找不到 {folder}，磁盘可能没有连接"))
                    .action(
                        Button::new("retry", "重试")
                            .icon(IconName::RotateCw)
                            .on_click(cx.listener(|this, _, _, cx| {
                                let downloads = services(cx).engine.downloads();
                                downloads.check_files();
                                downloads.retry_all();
                                this.measure(cx);
                            })),
                    )
                    .action(
                        Button::new("choose", "换个文件夹")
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
                Message::new(IconName::Download, "还没有下载过歌")
                    .text("在歌曲的菜单里选「下载」，没有网络时也能听")
                    .action(
                        Button::new("liked", "去我喜欢的音乐里挑")
                            .icon(IconName::Heart)
                            .on_click(|_, _, cx| navigator::go(Route::Liked, cx)),
                    )
            } else {
                let folder = state.folder.clone();
                Message::new(IconName::TriangleAlert, "下载的记录打不开")
                    .text("以前下载的文件都还在下载文件夹里，没有变")
                    .action(
                        Button::new("open", "打开下载文件夹")
                            .icon(IconName::FolderOpen)
                            .on_click(move |_, _, cx| open_folder(folder.clone(), cx)),
                    )
            })
        } else {
            None
        };
        if let Some(message) = whole {
            let body = div().child(message.below(px(96.)));
            return Half {
                header: self.header(true, window, cx),
                body: coming(body, moved, window, cx),
                guide: None,
                above: Vec::new(),
            };
        }
        let narrow = ListHeader::is_narrow(window, cx);
        let header = self.header(false, window, cx);
        let content = coming(div().child(self.content(cx)), self.turned, window, cx);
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
        Half {
            header,
            body: coming(body, moved, window, cx),
            guide: is_listed.then(|| list.read(cx).guide(cx)),
            above: SongList::above(&list, window, cx),
        }
    }
}

fn move_trouble(failure: &Failure, disk: &str) -> SharedString {
    match failure.kind {
        FailureKind::DiskFull => format!("{disk}空间不够").into(),
        FailureKind::NoPermission => "没有权限写入现在的文件夹".into(),
        FailureKind::NoFolder => "现在的文件夹打不开，磁盘可能没有连接".into(),
        FailureKind::InUse => "文件正被别的程序占用".into(),
        _ => "有的文件读不出来，或者写不进去".into(),
    }
}
