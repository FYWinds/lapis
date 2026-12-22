//! The music of this machine: the songs in the folders the user has chosen, by
//! song, album, artist and folder.

use std::cmp::Reverse;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, IntoElement, SharedString,
    Task, Window, div, prelude::*, px,
};
use lapis_files::{Group, Songs, find_groups};
use lapis_model::Origin;
use lapis_store::Opened;
use lapis_ui::format::{Calendar, length, size, thousands};
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, CardGrid, CardShape, FindField, Icon, IconButton, IconName,
    InputState, ListGuide, ListHeader, Message, PageScroll, Select, SelectOption, Spinner, Tabs,
    TrackColumn, TrackRow, TrackTable, metrics,
};

use super::folders::{self, Covers};
use super::groups::{self, GroupKind, LOCAL};
use super::halves::Cross;
use super::rows::{LocalKind, remove_local};
use super::shelf::{Renewed, Shelf, shelf};
use super::trouble::{self, Part, Trouble};
use super::{coming, name_of};
use crate::navigator;
use crate::playback::Turned;
use crate::route::Route;
use crate::services::services;
use crate::song_actions::Pick;
use crate::song_list::{
    BatchAct, ListSpec, SongList, TakingOut, TakingOutRun, count_found, sort_by_name,
};

/// Rows drawn while nothing is known.
const PENDING: usize = 12;
/// From these widths of the list on these columns are there, too.
const ADDED: f32 = 960.;
const SIZE: f32 = 720.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Songs,
    Albums,
    Artists,
    Folders,
    Trouble,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GroupOrder {
    /// The latest first.
    Added,
    Name,
    /// The one with the most songs first.
    Songs,
}

const ORDERS: [(GroupOrder, &str); 3] = [
    (GroupOrder::Added, "最近加入"),
    (GroupOrder::Name, "名字"),
    (GroupOrder::Songs, "歌最多"),
];

/// Groups in the order that is asked for, kept until something is different.
struct Sorted {
    songs: Arc<Songs>,
    kind: GroupKind,
    order: GroupOrder,
    words: SharedString,
    groups: Rc<[Group]>,
}

/// One half of a page, to be put together with the other one.
pub struct Half {
    pub header: ListHeader,
    pub body: AnyElement,
    pub guide: Option<ListGuide>,
    pub above: Vec<AnyElement>,
}

pub struct Local {
    scroll: PageScroll,
    shelf: Entity<Shelf>,
    list: Entity<SongList>,
    tab: Tab,
    turned: Option<Instant>,
    pub find: Entity<InputState>,
    /// How many of the downloads have the words that are looked for.
    elsewhere: usize,
    counting: Task<()>,
    order: GroupOrder,
    sorted: Option<Sorted>,
    covers: Covers,
    trouble: Trouble,
    open: Vec<Part>,
    is_shown: bool,
}

impl EventEmitter<Cross> for Local {}

/// The columns of a list of files.
pub fn file_columns(added: f32) -> crate::song_list::Columns {
    Rc::new(move |width, _| {
        use TrackColumn::*;
        let mut columns = vec![Index, Cover, Title, Album, Like];
        if width >= px(added) {
            columns.push(Added);
        }
        if width >= px(SIZE) {
            columns.push(Size);
        }
        columns.extend([Format, Duration]);
        columns
    })
}

/// What a list of songs of the library can do.
pub fn spec(source: lapis_player::queue::Source) -> ListSpec {
    let mut spec = ListSpec::new(source.clone());
    spec.columns = file_columns(ADDED);
    spec.labels = vec![(TrackColumn::Added, "加入时间".into())];
    spec.kind = Some(Rc::new(LocalKind { source }));
    spec.batch = vec![BatchAct::Play, BatchAct::Next, BatchAct::Keep];
    spec.taking_out = Some(TakingOut {
        icon: IconName::Trash,
        label: "从本地音乐移除…",
        short: "移除",
        run: TakingOutRun::Asks(Rc::new(|picks: Vec<Pick>, cx| {
            let songs = LocalKind::songs(&picks, cx);
            remove_local(songs, cx);
        })),
    });
    spec
}

impl Local {
    pub fn new(scroll: PageScroll, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let shelf = shelf(cx);
        let entries = shelf.read(cx).songs().clone();
        let list =
            cx.new(|cx| SongList::new(entries, spec(groups::local_source()), scroll.clone(), cx));
        cx.observe(&list, |_, _, cx| cx.notify()).detach();
        cx.observe(&shelf, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&shelf, Self::renewed).detach();
        let (playback, library, network) = {
            let services = services(cx);
            (
                services.playback.clone(),
                services.library.clone(),
                services.network.clone(),
            )
        };
        cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify())
            .detach();
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        cx.observe(&network, |_, _, cx| cx.notify()).detach();
        let find = cx.new(|cx| InputState::new(window, cx).placeholder("在本地音乐里找"));
        cx.observe(&find, |this, find, cx| {
            let words = find.read(cx).value();
            this.list
                .update(cx, |list, cx| list.look_for(words.clone(), cx));
            this.count_elsewhere(words, cx);
            cx.notify();
        })
        .detach();
        let state = shelf.read(cx).local().clone();
        Self {
            scroll,
            shelf,
            list,
            tab: Tab::Songs,
            turned: None,
            find,
            elsewhere: 0,
            counting: Task::ready(()),
            order: GroupOrder::Added,
            sorted: None,
            covers: folders::covers(&state),
            trouble: Trouble::new(&state.songs),
            open: Vec::new(),
            is_shown: true,
        }
    }

    fn renewed(&mut self, shelf: Entity<Shelf>, event: &Renewed, cx: &mut Context<Self>) {
        let &Renewed::Songs(moves) = event else {
            return;
        };
        let (entries, state) = {
            let shelf = shelf.read(cx);
            (shelf.songs().clone(), shelf.local().clone())
        };
        self.list
            .update(cx, |list, cx| list.renew(entries, moves, cx));
        self.trouble = Trouble::new(&state.songs);
        self.covers = folders::covers(&state);
        if self.tab == Tab::Trouble && self.trouble.count() == 0 && state.scan.is_none() {
            // What is said then stays until one goes elsewhere.
            self.open.clear();
        }
        cx.notify();
    }

    fn count_elsewhere(&mut self, words: SharedString, cx: &mut Context<Self>) {
        self.elsewhere = 0;
        if words.trim().is_empty() {
            self.counting = Task::ready(());
            return;
        }
        let entries = self.shelf.read(cx).downloaded().clone();
        let work = cx.background_spawn(async move { count_found(&entries, &words) });
        self.counting = cx.spawn(async move |this, cx| {
            let found = work.await;
            let _ = this.update(cx, |this, cx| {
                this.elsewhere = found;
                cx.notify();
            });
        });
    }

    /// Whether this is the half one sees.
    pub fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.is_shown = shown;
        let is_listed = shown && self.tab == Tab::Songs;
        self.list
            .update(cx, |list, cx| list.set_shown(is_listed, cx));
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

    pub fn show_playing(&mut self, cx: &mut Context<Self>) {
        self.turn_to(Tab::Songs, cx);
        self.list.read(cx).show_playing(cx);
    }

    pub fn play_all(&self, cx: &mut Context<Self>) {
        self.list.update(cx, |list, cx| list.play_all(cx));
    }

    pub fn is_playing(&self, cx: &App) -> bool {
        services(cx).playback.read(cx).plays_from(Origin::Local) == Some(true)
    }

    fn start_picking(&mut self, cx: &mut Context<Self>) {
        self.turn_to(Tab::Songs, cx);
        self.list.update(cx, |list, cx| {
            if list.is_picking() {
                list.drop_picks(cx);
            } else {
                list.start_picking(cx);
            }
        });
    }

    // Drawing.

    fn scanning(&self, folder: SharedString, count: usize, cx: &App) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let text = theme.text;
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .text_color(theme.text_secondary)
            .child(Spinner::new(px(14.), theme.accent))
            .child(format!("正在扫描「{folder}」"))
            .child(format!("已有 {} 首", thousands(count)))
            .child(
                div()
                    .id("stop-scan")
                    .cursor_pointer()
                    .text_color(text)
                    .hover(|style| style.underline())
                    .on_click(|_, _, cx| shelf(cx).update(cx, |shelf, cx| shelf.stop_scan(cx)))
                    .child("停下"),
            )
    }

    fn header(&self, bare: bool, cx: &mut Context<Self>) -> ListHeader {
        let shelf = self.shelf.read(cx);
        let state = shelf.local().clone();
        let is_ready = shelf.is_ready();
        let pending = shelf.pending();
        let count = (pending > 0).then(|| (thousands(pending).into(), "还没下载完".into()));
        let header = ListHeader::new("header", &self.scroll, LOCAL).other(
            groups::DOWNLOADS,
            false,
            count,
            |_, _, cx| navigator::go(Route::Downloads, cx),
        );
        if bare {
            return header;
        }
        let songs = state.songs.all();
        let mut header = header;
        if let Some(scan) = state.scan {
            let folder = state.folders.iter().find(|folder| folder.id == scan.folder);
            let name = folder.map_or_else(String::new, |folder| name_of(&folder.path));
            header = header.line(self.scanning(name.into(), songs.len(), cx));
        } else if is_ready {
            header = header.fact(format!("{} 首", thousands(songs.len())));
            let here = state.folders.iter().filter(|folder| folder.here);
            let (time, bytes) = here.fold((std::time::Duration::ZERO, 0), |(time, bytes), it| {
                (time + it.duration, bytes + it.size)
            });
            if !songs.is_empty() {
                header = header.fact(length(time)).fact(size(bytes));
            }
            let scanned = state.folders.iter().filter_map(|folder| folder.scanned_at);
            if let Some(at) = scanned.max() {
                header = header.fact(format!("{}扫描过", Calendar::now().ago(at)));
            }
        } else {
            header = header.line(
                lapis_ui::Skeleton::new()
                    .w(px(220.))
                    .h(px(10.))
                    .rounded_full(),
            );
        }
        let is_empty = songs.is_empty();
        let (label, icon) = if self.is_playing(cx) {
            ("暂停", IconName::PauseFilled)
        } else {
            ("播放全部", IconName::PlayFilled)
        };
        header
            .action(
                Button::new("play-all", label)
                    .icon(icon)
                    .variant(ButtonVariant::Primary)
                    .min_width(px(102.))
                    .disabled(is_empty)
                    .on_click(cx.listener(|this, _, _, cx| this.play_all(cx))),
            )
            .action(
                Button::new("shuffle-all", "随机播放")
                    .icon(IconName::Shuffle)
                    .disabled(is_empty)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.list.update(cx, |list, cx| list.play_shuffled(cx));
                    })),
            )
            .action(
                Button::new("add-folder", "添加文件夹")
                    .icon(IconName::FolderPlus)
                    .on_click(|_, _, cx| folders::choose(cx)),
            )
            .action(
                IconButton::new("rescan", IconName::RefreshCw)
                    .tooltip("重新扫描")
                    .disabled(state.scan.is_some())
                    .on_click(|_, _, cx| {
                        shelf_scan(cx);
                    }),
            )
            .action(
                IconButton::new("pick", IconName::ListChecks)
                    .tooltip("多选")
                    .disabled(is_empty)
                    .on_click(cx.listener(|this, _, _, cx| this.start_picking(cx))),
            )
    }

    fn tabs(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let shelf = self.shelf.read(cx);
        let state = shelf.local();
        let mut tabs = vec![
            (Tab::Songs, "歌曲", state.songs.all().len()),
            (Tab::Albums, "专辑", 0),
            (Tab::Artists, "歌手", 0),
            (Tab::Folders, "文件夹", state.folders.len()),
        ];
        let trouble = self.trouble.count();
        if trouble > 0 || self.tab == Tab::Trouble {
            tabs.push((Tab::Trouble, "需要处理", trouble));
        }
        let selected = tabs.iter().position(|(tab, ..)| *tab == self.tab);
        let mut row = Tabs::new("tabs", selected.unwrap_or(0))
            .items(tabs.iter().map(|(_, name, _)| *name))
            .divider(true);
        for (at, (_, _, count)) in tabs.iter().enumerate() {
            if *count > 0 {
                row = row.count(at, thousands(*count));
            }
        }
        let this = cx.entity();
        let order: Vec<Tab> = tabs.into_iter().map(|(tab, ..)| tab).collect();
        let row = row.on_change(move |index, _, cx| {
            this.update(cx, |this, cx| this.turn_to(order[index], cx));
        });
        let is_grouped = matches!(self.tab, Tab::Albums | Tab::Artists);
        if !is_grouped && self.tab != Tab::Songs {
            return row;
        }
        let sort = is_grouped.then(|| {
            let at = ORDERS.iter().position(|(order, _)| *order == self.order);
            let this = cx.entity();
            Select::new("order", at.unwrap_or(0))
                .options(ORDERS.map(|(_, name)| SelectOption::new(name)))
                .on_change(move |index, _, cx| {
                    this.update(cx, |this, cx| {
                        this.order = ORDERS[index].0;
                        cx.notify();
                    });
                })
        });
        row.tools(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .children(sort)
                .child(FindField::new("find", &self.find)),
        )
    }

    fn sorted(&mut self, kind: GroupKind, cx: &App) -> Rc<[Group]> {
        let songs = self.shelf.read(cx).local().songs.clone();
        let words = self.find.read(cx).value();
        let words = SharedString::from(words.trim().to_owned());
        if let Some(sorted) = &self.sorted
            && Arc::ptr_eq(&sorted.songs, &songs)
            && (sorted.kind, sorted.order) == (kind, self.order)
            && sorted.words == words
        {
            return sorted.groups.clone();
        }
        let all = match kind {
            GroupKind::Album => songs.albums(),
            GroupKind::Artist => songs.artists(),
        };
        let mut groups = if words.is_empty() {
            all.to_vec()
        } else {
            find_groups(&all, &words)
        };
        sort_by_name(&mut groups, |group| &group.name);
        let order = self.order;
        groups.sort_by_key(|group| {
            let most = match order {
                GroupOrder::Added => group.added_at,
                GroupOrder::Name => 0,
                GroupOrder::Songs => group.songs.len() as i64,
            };
            // What has no name comes last.
            (group.name.is_empty(), Reverse(most))
        });
        let groups: Rc<[Group]> = groups.into();
        self.sorted = Some(Sorted {
            songs,
            kind,
            order: self.order,
            words,
            groups: groups.clone(),
        });
        groups
    }

    fn cards(&mut self, kind: GroupKind, cx: &mut Context<Self>) -> AnyElement {
        let groups = self.sorted(kind, cx);
        if groups.is_empty() {
            if self.find.read(cx).value().trim().is_empty() {
                let (icon, title) = match kind {
                    GroupKind::Album => (IconName::Album, "还没有专辑"),
                    GroupKind::Artist => (IconName::MicVocal, "还没有歌手"),
                };
                return Message::new(icon, title).into_any_element();
            }
            return Message::new(IconName::Search, "没有找到")
                .text("换个词试试")
                .into_any_element();
        }
        let shape = match kind {
            GroupKind::Album => CardShape::Square,
            GroupKind::Artist => CardShape::Round,
        };
        let names = groups.clone();
        let grid = CardGrid::new(shape, groups.len(), move |at, width, window, cx| {
            groups::card(kind, &groups[at], width, window, cx)
        })
        .titles(move |at| kind.title(&names[at]));
        div().pt(px(10.)).pb(px(24.)).child(grid).into_any_element()
    }

    fn songs(&self, cx: &mut Context<Self>) -> AnyElement {
        if !self.shelf.read(cx).is_ready() {
            return pending(&self.scroll, ADDED, "加入时间");
        }
        if self.list.read(cx).is_empty() {
            let is_scanning = self.shelf.read(cx).local().scan.is_some();
            if is_scanning {
                return Message::new(IconName::FolderSearch, "正在找")
                    .text("找到的歌会一首首出现在这里")
                    .into_any_element();
            }
            return Message::new(IconName::FolderSearch, "文件夹里没有歌")
                .text("往里面放几首，或者换一个文件夹")
                .action(
                    Button::new("folders", "看看文件夹")
                        .icon(IconName::Folder)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.turn_to(Tab::Folders, cx);
                        })),
                )
                .into_any_element();
        }
        div()
            .children(found_elsewhere(
                groups::DOWNLOADS,
                self.elsewhere,
                {
                    let words = self.find.read(cx).value();
                    cx.listener(move |_, _: &gpui::ClickEvent, _, cx| {
                        cx.emit(Cross(words.clone()));
                    })
                },
                cx,
            ))
            .child(self.list.clone())
            .into_any_element()
    }

    pub fn view(
        &mut self,
        moved: Option<Instant>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Half {
        let state = self.shelf.read(cx).local().clone();
        let is_bare = state.loaded && state.folders.is_empty();
        let header = self.header(is_bare, cx);
        if is_bare {
            let message = Message::new(IconName::FolderPlus, "把电脑里的歌放进来")
                .text("选一个文件夹，里面的歌会出现在这里。文件留在原来的地方")
                .action(
                    Button::new("add-first", "添加文件夹")
                        .icon(IconName::FolderPlus)
                        .variant(ButtonVariant::Primary)
                        .on_click(|_, _, cx| folders::choose(cx)),
                )
                .below(px(96.));
            let body = coming(div().child(message), moved, window, cx);
            return Half {
                header,
                body,
                guide: None,
                above: Vec::new(),
            };
        }
        let content = match self.tab {
            Tab::Songs => self.songs(cx),
            Tab::Albums => self.cards(GroupKind::Album, cx),
            Tab::Artists => self.cards(GroupKind::Artist, cx),
            Tab::Folders => {
                let shelf = self.shelf.clone();
                let covers = std::mem::take(&mut self.covers);
                let view = shelf.update(cx, |shelf, cx| folders::view(shelf, &covers, window, cx));
                self.covers = covers;
                view
            }
            Tab::Trouble => {
                let this = cx.entity();
                let toggle = move |part: Part, cx: &mut App| {
                    this.update(cx, |this, cx| {
                        match this.open.iter().position(|it| *it == part) {
                            Some(at) => {
                                this.open.remove(at);
                            }
                            None => this.open.push(part),
                        }
                        cx.notify();
                    });
                };
                trouble::view(&self.trouble, &self.open, toggle, px(200.), window, cx)
            }
        };
        let content = coming(div().child(content), self.turned, window, cx);
        let body = div()
            .child(
                div()
                    .px(px(metrics::GUTTER))
                    .pb(px(8.))
                    .child(self.tabs(cx)),
            )
            .children(forgetful(&state, cx))
            .child(content);
        let is_listed = self.tab == Tab::Songs && !self.list.read(cx).is_empty();
        Half {
            header,
            body: coming(body, moved, window, cx),
            guide: is_listed.then(|| self.list.read(cx).guide(cx)),
            above: SongList::above(&self.list, window, cx),
        }
    }
}

fn shelf_scan(cx: &mut App) {
    shelf(cx).update(cx, |shelf, cx| shelf.scan(None, cx));
}

/// What was known is lost, or nothing is written down from now on.
fn forgetful(state: &lapis_files::LibraryState, cx: &App) -> Option<AnyElement> {
    let said = match state.opened {
        Opened::AsLeft => return None,
        // Which folders there are is written down elsewhere.
        Opened::Replaced(_) if state.scan.is_some() => {
            "本地音乐的记录打不开，正在重新扫描。你的文件没有变"
        }
        Opened::Replaced(_) => "本地音乐的记录打不开，已经重新扫描了一遍。你的文件没有变",
        Opened::InMemory(_) => "本地音乐的记录打不开，这次的改动关掉以后不会记住。你的文件没有变",
    };
    let theme = cx.theme();
    Some(
        div()
            .px(px(metrics::GUTTER))
            .pb(px(8.))
            .text_size(theme.text_small)
            .text_color(theme.text_secondary)
            .child(said)
            .into_any_element(),
    )
}

/// Bars where the rows will be.
pub fn pending(scroll: &PageScroll, added: f32, time: &'static str) -> AnyElement {
    let columns = file_columns(added);
    TrackTable::new("pending", PENDING, scroll, |index, _, _| {
        TrackRow::loading(index, index)
    })
    .columns(move |width| columns(width, PENDING))
    .labels([(TrackColumn::Added, time.into())])
    .into_any_element()
}

/// The other half has what is looked for as well.
pub fn found_elsewhere(
    name: &'static str,
    count: usize,
    open: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Option<AnyElement> {
    if count == 0 {
        return None;
    }
    let theme = cx.theme();
    let ink = theme.text_secondary;
    let (hover, pressed, text) = (theme.hover, theme.pressed, theme.text);
    let icon = |icon| Icon::new(icon).size(px(14.)).color(ink);
    let button = div()
        .id("found-elsewhere")
        .h(px(30.))
        .pl(px(12.))
        .pr(px(8.))
        .flex()
        .items_center()
        .gap(px(7.))
        .rounded(px(15.))
        .bg(hover)
        .text_size(theme.text_small)
        .text_color(ink)
        .cursor_pointer()
        .hover(move |style| style.bg(pressed).text_color(text))
        .on_click(open)
        .child(icon(IconName::Search))
        .child(format!("「{name}」里也有 {} 首", thousands(count)))
        .child(icon(IconName::ChevronRight));
    Some(
        div()
            .px(px(metrics::GUTTER))
            .pb(px(6.))
            .flex()
            .child(button)
            .into_any_element(),
    )
}
