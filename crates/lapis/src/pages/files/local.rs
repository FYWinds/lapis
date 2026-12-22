//! The music of this machine: the songs in the folders the user has chosen, by
//! song, album, artist and folder.

use std::cmp::Reverse;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, SharedString, Window, div,
    prelude::*, px,
};
use lapis_files::{Group, Songs, find_groups};
use lapis_store::Opened;
use lapis_ui::format::{Calendar, length, size, thousands};
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, CardGrid, CardShape, FindField, IconButton, IconName,
    InputState, ListHeader, Message, PageScroll, Select, SelectOption, Spinner, Tabs, metrics,
};

use super::folders::{self, Covers};
use super::groups::{self, GroupKind, LOCAL};
use super::halves::{Elsewhere, View};
use super::list::{self, LIBRARY};
use super::name_of;
use super::shelf::{Renewed, Shelf, shelf};
use super::trouble::{self, Part, Trouble};
use crate::navigator;
use crate::pages::common::come;
use crate::pages::listing::{pick_button, play_button, shuffle_button};
use crate::playback::Turned;
use crate::route::Route;
use crate::services::services;
use crate::song_list::{SongList, sort_by_name};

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

pub struct Local {
    scroll: PageScroll,
    shelf: Entity<Shelf>,
    pub list: Entity<SongList>,
    tab: Tab,
    turned: Option<Instant>,
    pub find: Entity<InputState>,
    pub elsewhere: Entity<Elsewhere>,
    order: GroupOrder,
    sorted: Option<Sorted>,
    covers: Covers,
    trouble: Trouble,
    open: Vec<Part>,
    is_shown: bool,
}

impl Local {
    pub fn new(scroll: PageScroll, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let shelf = shelf(cx);
        let entries = shelf.read(cx).songs().clone();
        let list = cx.new(|cx| {
            SongList::new(
                entries,
                list::library(groups::local_source()),
                scroll.clone(),
                cx,
            )
        });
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
            let entries = this.shelf.read(cx).downloaded().clone();
            (this.elsewhere).update(cx, |it, cx| it.look(words, entries, cx));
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
            elsewhere: cx.new(|_| Elsewhere::new(groups::DOWNLOADS)),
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

    fn start_picking(&mut self, cx: &mut Context<Self>) {
        self.turn_to(Tab::Songs, cx);
        self.list.update(cx, SongList::toggle_picking);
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
        let list = Some(&self.list);
        header
            .action(play_button(list, cx).disabled(is_empty))
            .action(shuffle_button(list, cx).disabled(is_empty))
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
                pick_button(cx.listener(|this, _, _, cx| this.start_picking(cx)))
                    .disabled(is_empty),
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
            return LIBRARY.pending(&self.scroll);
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
            .child(self.elsewhere.clone())
            .child(self.list.clone())
            .into_any_element()
    }

    pub fn view(
        &mut self,
        moved: Option<Instant>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> View {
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
            let body = come(div().child(message), moved, window, cx);
            return View {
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
                shelf.update(cx, |shelf, cx| {
                    folders::view(shelf, &self.covers, window, cx)
                })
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
        let content = come(div().child(content), self.turned, window, cx);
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
        View {
            header,
            body: come(body, moved, window, cx),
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
