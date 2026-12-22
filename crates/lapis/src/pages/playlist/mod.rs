//! A playlist: what it is, then its songs, what people wrote about it, and what
//! else there is to know.

mod details;

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, Render, SharedString, Task,
    WeakEntity, Window, div, prelude::*, px,
};
use lapis_model::{
    ErrorKind, Load, Origin, Phase, Playlist, PlaylistId, PlaylistKind, SongId, SongTagGroup,
    Thread,
};
use lapis_store::Pin;
use lapis_ui::format::{self, Calendar, thousands};
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, Chip, ComponentMeta, ComponentUse, DropdownMenu, FindField,
    IconButton, IconName, InputState, Menu, MenuItem, Message, PageFrame, PageHeader, PageRoom,
    PageScroll, Popover, ShownToast, Tabs, Toast, ToastTone, TrackRow, TrackTable, component_meta,
    metrics, motion, show_toast, toast,
};

use self::details::Details;
use crate::account::{self, Act};
use crate::comments::Comments;
use crate::library::{LibraryEvent, SongsChange};
use crate::navigator::{HEADLINE_COVER, Headline, Page};
use crate::playback::{self, Turned};
use crate::route::Route;
use crate::services::services;
use crate::song_actions;
use crate::song_list::{Entry, Gone, ListSpec, Moved, SongList, TakingOut, TakingOutRun};
use crate::tag_picker::{PickedTags, PickerGroup, TagPicker};
use crate::{arrangement, artwork, dialogs, navigator, network, words};

static META: ComponentMeta = component_meta!("PlaylistPage");

/// Adding up the lengths of more songs than this would mean asking for them.
const SUMMED: usize = 1_000;
/// Rows drawn while nothing is known.
const PENDING: usize = 12;
/// How long what is in a tab takes to come up, and from how far below.
const COME: Duration = Duration::from_millis(360);
const BELOW: f32 = 6.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Songs,
    Comments,
    Details,
}

/// Which of the liked songs have a tag, of which one can pick several.
struct TagFilter {
    picker: Entity<TagPicker>,
    groups: Vec<SongTagGroup>,
    _asking: Task<()>,
}

pub struct PlaylistPage {
    id: PlaylistId,
    playlist: Load<Playlist>,
    songs: Option<Entity<SongList>>,
    comments: Option<Entity<Comments>>,
    details: Option<Entity<Details>>,
    find: Entity<InputState>,
    filter: Option<TagFilter>,
    tab: Tab,
    /// When another tab was chosen.
    turned: Option<Instant>,
    /// What the service has not taken yet; it goes on when the page is left.
    is_reloading: bool,
    /// Songs that were unliked here and can come back.
    unliked: HashMap<SongId, (Rc<Gone>, ShownToast)>,
    /// The row that plays is to be shown once the songs are there.
    shows_playing: bool,
    scroll: PageScroll,
    asking: Task<()>,
}

impl PlaylistPage {
    pub fn new(id: PlaylistId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // The buttons say whether this playlist is the one that plays.
        let (playback, library) = {
            let services = services(cx);
            (services.playback.clone(), services.library.clone())
        };
        cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify())
            .detach();
        cx.subscribe(&library, Self::library_changed).detach();
        // Whether it is subscribed to.
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        let find = cx.new(|cx| InputState::new(window, cx).placeholder("在歌单里找"));
        cx.observe(&find, |this, find, cx| {
            let words = find.read(cx).value();
            if let Some(songs) = &this.songs {
                songs.update(cx, |songs, cx| songs.look_for(words, cx));
            }
            cx.notify();
        })
        .detach();
        let mut this = Self {
            id,
            playlist: Load::default(),
            songs: None,
            comments: None,
            details: None,
            find,
            filter: None,
            tab: Tab::Songs,
            turned: None,
            is_reloading: false,
            unliked: HashMap::new(),
            shows_playing: false,
            scroll: PageScroll::new(),
            asking: Task::ready(()),
        };
        this.load(cx);
        this
    }

    fn library_changed(
        &mut self,
        _: Entity<crate::library::Library>,
        event: &LibraryEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            LibraryEvent::Songs(id) if *id == self.id => self.reload(cx),
            LibraryEvent::Edited(new) if new.summary.id == self.id => {
                if let Some(playlist) = self.playlist.value_mut() {
                    playlist.summary.title = new.summary.title.clone();
                    playlist.summary.artwork = new.summary.artwork.clone();
                    playlist.summary.private = new.summary.private;
                    playlist.description = new.description.clone();
                    playlist.tags = new.tags.clone();
                    let playlist = playlist.clone();
                    if let Some(details) = &self.details {
                        details.update(cx, |details, cx| details.set_playlist(playlist, cx));
                    }
                }
                cx.notify();
            }
            LibraryEvent::StillLiked(song) => {
                if let (Some((gone, said)), Some(songs)) = (self.unliked.remove(song), &self.songs)
                {
                    said.withdraw(cx);
                    songs.update(cx, |songs, cx| songs.put_back(&gone, cx));
                }
            }
            LibraryEvent::Songs(_) | LibraryEvent::Edited(_) => {}
        }
    }

    // Getting it.

    /// Shows what was kept from last time until the service has answered.
    fn load(&mut self, cx: &mut Context<Self>) {
        self.playlist.begin();
        cx.notify();
        let answer = services(cx).backend().playlist(self.id);
        let kept = services(cx).engine.profile().cached_playlist(self.id);
        self.asking = cx.spawn(async move |this, cx| {
            let kept = async {
                if let Ok(Some(kept)) = kept.await {
                    let _ = this.update(cx, |this, cx| {
                        if this.playlist.value().is_none() {
                            this.show(kept.value, cx);
                            this.playlist.begin();
                            cx.notify();
                        }
                    });
                }
            };
            // Both at once: what is kept only counts while it is the first.
            let mut answer = std::pin::pin!(answer);
            let first = futures_lite::future::or(
                async {
                    kept.await;
                    None
                },
                async { Some((&mut answer).await) },
            )
            .await;
            let answer = match first {
                Some(answer) => answer,
                None => answer.await,
            };
            let _ = this.update(cx, |this, cx| this.loaded(answer, cx));
        });
    }

    /// Asks again, for a list that is on screen already.
    fn reload(&mut self, cx: &mut Context<Self>) {
        self.is_reloading = true;
        let answer = services(cx).backend().playlist(self.id);
        self.asking = cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.is_reloading = false;
                this.loaded(answer, cx);
            });
        });
    }

    fn loaded(&mut self, answer: lapis_model::Result<Playlist>, cx: &mut Context<Self>) {
        network::heard(&answer, cx);
        match answer {
            Ok(playlist) => {
                let kept = services(cx)
                    .engine
                    .profile()
                    .cache_playlist(playlist.clone());
                cx.background_spawn(async move {
                    if let Err(error) = kept.await {
                        log::warn!("the playlist was not kept: {error}");
                    }
                })
                .detach();
                self.show(playlist, cx);
            }
            Err(error) => {
                if matches!(error.kind, ErrorKind::NotFound | ErrorKind::Denied) {
                    // What is kept of it is of no use either.
                    self.playlist.clear();
                    self.songs = None;
                } else if self.playlist.value().is_some() && error.kind != ErrorKind::Offline {
                    let old = Toast::new("没能刷新，这里是上次的内容");
                    let old = old.description(words::trouble(&error));
                    toast(cx, old.tone(ToastTone::Error));
                }
                self.playlist.finish(Err(error));
            }
        }
        cx.notify();
    }

    fn show(&mut self, mut playlist: Playlist, cx: &mut Context<Self>) {
        let known = std::mem::take(&mut playlist.songs);
        if !known.is_empty() {
            let songs = services(cx).songs.clone();
            songs.update(cx, |songs, cx| songs.add(known, cx));
        }
        let is_same =
            (self.playlist.value()).is_some_and(|before| before.entries == playlist.entries);
        let entries = || playlist.entries.iter().map(Entry::from).collect();
        match &self.songs {
            Some(_) if is_same => {}
            Some(songs) => songs.update(cx, |songs, cx| songs.replace(entries(), cx)),
            None => {
                let spec = Self::spec(&playlist, cx);
                let songs = cx.new(|cx| SongList::new(entries(), spec, self.scroll.clone(), cx));
                // The numbers in the header, and where dragging the scroll bar
                // rests.
                cx.observe(&songs, |_, _, cx| cx.notify()).detach();
                if self.shows_playing {
                    songs.read(cx).show_playing(cx);
                }
                self.songs = Some(songs);
            }
        }
        if let Some(details) = &self.details {
            let playlist = playlist.clone();
            details.update(cx, |details, cx| details.set_playlist(playlist, cx));
        }
        self.playlist = Load::ready(playlist);
        cx.notify();
    }

    /// What can be done with the songs depends on whose playlist it is.
    fn spec(playlist: &Playlist, cx: &mut Context<Self>) -> ListSpec {
        let mut spec = ListSpec::new(playback::source(&playlist.summary));
        let page = cx.entity().downgrade();
        match playlist.summary.kind {
            PlaylistKind::Own => {
                let removing = page.clone();
                spec.taking_out = Some(TakingOut {
                    icon: IconName::Trash,
                    label: "从歌单移除",
                    short: "移除",
                    run: TakingOutRun::AtOnce(Rc::new(move |list, gone, cx| {
                        let _ = removing.update(cx, |page, cx| page.remove(list, gone, cx));
                    })),
                });
                spec.on_order = Some(Rc::new(move |list, moved, cx| {
                    let _ = page.update(cx, |page, cx| page.order(list, moved, cx));
                }));
            }
            PlaylistKind::Liked => {
                spec.taking_out = Some(TakingOut {
                    icon: IconName::HeartOff,
                    label: "取消喜欢",
                    short: "取消喜欢",
                    run: TakingOutRun::AtOnce(Rc::new(move |list, gone, cx| {
                        let _ = page.update(cx, |page, cx| page.unlike(list, gone, cx));
                    })),
                });
            }
            PlaylistKind::Subscribed | PlaylistKind::Other => {}
        }
        spec
    }

    // Changing its songs.

    fn remove(&mut self, list: WeakEntity<SongList>, gone: Rc<Gone>, cx: &mut Context<Self>) {
        let id = self.id;
        let library = services(cx).library.clone();
        let change = SongsChange::Remove(gone.songs.clone());
        let answer = library.update(cx, |library, cx| library.change_songs(id, change, cx));
        let (back, restored) = (list.clone(), gone.clone());
        let said = taken(&gone, "已移除").icon(IconName::Trash);
        let said = show_toast(
            cx,
            said.action("撤销", move |_, cx| {
                let _ = back.update(cx, |list, cx| list.put_back(&restored, cx));
                // The page may be gone, or show it anew.
                let order = (back.read_with(cx, |list, _| list.ids()))
                    .unwrap_or_else(|_| restored.all.clone());
                let change = SongsChange::Restore {
                    songs: restored.songs.clone(),
                    order,
                };
                let library = services(cx).library.clone();
                let answer = library.update(cx, |library, cx| library.change_songs(id, change, cx));
                let (list, gone) = (back.clone(), restored.clone());
                cx.spawn(async move |cx| {
                    let answer = answer.await;
                    cx.update(|cx| match answer {
                        Ok(()) if list.upgrade().is_none() => {
                            library.update(cx, |library, cx| library.tell_songs(id, cx));
                        }
                        Ok(()) => {}
                        Err(error) => {
                            complain("没能撤销", &error, cx);
                            let _ = list.update(cx, |list, cx| list.leave_out(&gone, cx));
                        }
                    });
                })
                .detach();
            }),
        );
        cx.spawn(async move |_, cx| {
            if let Err(error) = answer.await {
                cx.update(|cx| {
                    said.withdraw(cx);
                    let _ = list.update(cx, |list, cx| list.put_back(&gone, cx));
                    complain("没能从歌单移除", &error, cx);
                });
            }
        })
        .detach();
    }

    fn unlike(&mut self, list: WeakEntity<SongList>, gone: Rc<Gone>, cx: &mut Context<Self>) {
        let library = services(cx).library.clone();
        library.update(cx, |library, cx| {
            for &song in &gone.songs {
                library.set_liked(song, false, cx);
            }
        });
        let page = cx.entity().downgrade();
        let said = taken(&gone, "已取消喜欢").icon(IconName::HeartOff);
        let back = gone.clone();
        let said = show_toast(
            cx,
            said.action("撤销", move |_, cx| {
                let library = services(cx).library.clone();
                library.update(cx, |library, cx| {
                    // Each goes to the top, so the first one is liked last.
                    for &song in back.songs.iter().rev() {
                        library.set_liked(song, true, cx);
                    }
                });
                let _ = list.update(cx, |list, cx| list.put_back(&back, cx));
                let _ = page.update(cx, |page, _| {
                    page.unliked
                        .retain(|_, (other, _)| !Rc::ptr_eq(other, &back));
                });
            }),
        );
        for &song in &gone.songs {
            self.unliked.insert(song, (gone.clone(), said));
        }
    }

    fn order(&mut self, list: WeakEntity<SongList>, moved: Moved, cx: &mut Context<Self>) {
        let id = self.id;
        let library = services(cx).library.clone();
        let change = SongsChange::Order(moved.songs.clone());
        let answer = library.update(cx, |library, cx| library.change_songs(id, change, cx));
        let moved = Rc::new(moved);
        let page = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let answer = answer.await;
            cx.update(|cx| match answer {
                Ok(()) => {
                    let said = Toast::new("顺序已保存").icon(IconName::Check);
                    toast(
                        cx,
                        said.action("撤销", move |_, cx| {
                            Self::order_back(id, &list, &moved, &page, cx);
                        }),
                    );
                }
                Err(error) => Self::not_ordered(&error, &list, &moved, &page, cx),
            });
        })
        .detach();
    }

    fn order_back(
        id: PlaylistId,
        list: &WeakEntity<SongList>,
        moved: &Rc<Moved>,
        page: &WeakEntity<Self>,
        cx: &mut App,
    ) {
        let _ = list.update(cx, |list, cx| list.move_back(moved, cx));
        let library = services(cx).library.clone();
        let change = SongsChange::Order(moved.back.clone());
        let answer = library.update(cx, |library, cx| library.change_songs(id, change, cx));
        let page = page.clone();
        cx.spawn(async move |cx| {
            if let Err(error) = answer.await {
                cx.update(|cx| {
                    complain("没能撤销", &error, cx);
                    let _ = page.update(cx, |page, cx| page.reload(cx));
                });
            }
        })
        .detach();
    }

    fn not_ordered(
        error: &lapis_model::Error,
        list: &WeakEntity<SongList>,
        moved: &Rc<Moved>,
        page: &WeakEntity<Self>,
        cx: &mut App,
    ) {
        let _ = list.update(cx, |list, cx| list.move_back(moved, cx));
        if error.kind == ErrorKind::Outdated {
            toast(cx, Toast::new("歌单在别处改过，已经换成最新的"));
            let _ = page.update(cx, |page, cx| page.reload(cx));
        } else {
            complain("顺序没存上", error, cx);
        }
    }

    // What the header offers.

    fn is_playing(&self, cx: &App) -> bool {
        let playback = services(cx).playback.read(cx);
        playback.is_from(Origin::Playlist(self.id)) && playback.is_playing()
    }

    fn with_songs(&self, cx: &mut App, act: impl FnOnce(&SongList, &mut App)) {
        if let Some(songs) = self.songs.clone() {
            songs.update(cx, |songs, cx| act(songs, cx));
        }
    }

    fn turn_to(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab == tab {
            return;
        }
        self.tab = tab;
        self.turned = Some(Instant::now());
        if let Some(songs) = &self.songs {
            songs.update(cx, |songs, cx| {
                songs.set_shown(tab == Tab::Songs, cx);
                if tab == Tab::Details {
                    songs.fill(cx);
                }
            });
        }
        cx.notify();
    }

    fn start_picking(&mut self, cx: &mut Context<Self>) {
        self.turn_to(Tab::Songs, cx);
        if let Some(songs) = &self.songs {
            songs.update(cx, |songs, cx| {
                if songs.is_picking() {
                    songs.drop_picks(cx);
                } else {
                    songs.start_picking(cx);
                }
            });
        }
    }

    fn is_subscribed(&self, cx: &App) -> bool {
        let library = services(cx).library.read(cx);
        (library.playlist(self.id)).is_some_and(|it| it.kind == PlaylistKind::Subscribed)
    }

    fn subscribe(&mut self, cx: &mut Context<Self>) {
        let Some(playlist) = self.playlist.value() else {
            return;
        };
        let subscribed = !self.is_subscribed(cx);
        dialogs::subscribe(playlist.summary.clone(), subscribed, cx);
    }

    /// Gets whatever is not known yet first.
    fn download_all(&self, cx: &mut Context<Self>) {
        let Some(songs) = self.songs.clone() else {
            return;
        };
        songs.update(cx, |songs, cx| songs.fill(cx));
        cx.spawn(async move |_, cx| {
            loop {
                let known = songs.read_with(cx, |songs, _| songs.known());
                if known.missing == 0 {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
            }
            cx.update(|cx| {
                let plays = |song: &&Arc<lapis_model::Song>| {
                    song.access.play == lapis_model::Playability::Playable
                };
                let all = songs.read(cx).songs(cx).filter(plays).cloned().collect();
                song_actions::download(all, cx);
            });
        })
        .detach();
    }

    fn menu(this: &Entity<Self>, cx: &App) -> Menu {
        let page = this.read(cx);
        let Some(playlist) = page.playlist.value() else {
            return Menu::new();
        };
        let (id, title) = (page.id, playlist.summary.title.clone());
        let is_empty = page.count(cx) == 0;
        let (play, shuffle, download) = (this.clone(), this.clone(), this.clone());
        let link = title.clone();
        let menu = Menu::new()
            .item(
                MenuItem::new("播放")
                    .icon(IconName::Play)
                    .disabled(is_empty)
                    .on_select(move |_, cx| {
                        play.update(cx, |page, cx| page.with_songs(cx, SongList::play_anew));
                    }),
            )
            .item(
                MenuItem::new("随机播放")
                    .icon(IconName::Shuffle)
                    .disabled(is_empty)
                    .on_select(move |_, cx| {
                        shuffle.update(cx, |page, cx| page.with_songs(cx, SongList::play_shuffled));
                    }),
            )
            .separator();
        let pin = match playlist.summary.kind {
            PlaylistKind::Liked => Pin::Liked,
            _ => Pin::Playlist(id),
        };
        let is_pinned = services(cx).arrangement.read(cx).is_pinned(pin);
        let (label, icon) = if is_pinned {
            ("从侧栏取消", IconName::PinOff)
        } else {
            ("钉到侧栏", IconName::Pin)
        };
        let name = SharedString::from(title.clone());
        let menu = menu
            .item(MenuItem::new(label).icon(icon).on_select(move |_, cx| {
                arrangement::pin(pin, !is_pinned, name.clone(), cx);
            }))
            .item(
                MenuItem::new("复制链接")
                    .icon(IconName::Link)
                    .on_select(move |_, cx| song_actions::copy_link("playlist", id.0, &link, cx)),
            )
            .item(
                MenuItem::new("下载全部")
                    .icon(IconName::Download)
                    .disabled(is_empty)
                    .on_select(move |_, cx| {
                        download.update(cx, |page, cx| page.download_all(cx));
                    }),
            );
        if playlist.summary.kind != PlaylistKind::Own {
            return menu;
        }
        menu.separator().item(
            MenuItem::new("删除歌单")
                .icon(IconName::Trash)
                .danger()
                .on_select(move |_, cx| dialogs::delete_playlist(id, title.clone(), cx)),
        )
    }

    // Drawing.

    /// How many songs there are now.
    fn count(&self, cx: &App) -> usize {
        self.songs.as_ref().map_or(0, |songs| songs.read(cx).len())
    }

    /// The length of all songs together, once all are known.
    fn length(&self, cx: &App) -> Option<Duration> {
        let songs = self.songs.as_ref()?.read(cx);
        let known = songs.known();
        let is_whole = known.missing == 0 && known.failed == 0;
        (is_whole && (1..=SUMMED).contains(&songs.len())).then_some(known.length)
    }

    fn header(
        &self,
        playlist: &Playlist,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let summary = &playlist.summary;
        let count = self.count(cx);
        let is_empty = count == 0;
        let size = PageHeader::cover_size(window, cx);
        let cover = artwork::cover(&summary.artwork, summary.id.0, size, window, cx);
        let mut header = PageHeader::new("header", &self.scroll, summary.title.clone())
            .cover(cover)
            .kind(if summary.private {
                "歌单 · 只有自己能看到"
            } else {
                "歌单"
            })
            .introduction(playlist.description.clone())
            .fact(format!("{} 首", thousands(count)));
        if let Some(owner) = &summary.owner {
            let (id, picture) = (owner.id, px(20.));
            let picture = artwork::cover(&owner.avatar, id.0, picture, window, cx);
            let picture = match picture {
                lapis_ui::CoverArt::Picture(picture) => Some(picture.into()),
                _ => None,
            };
            header = header.owner(owner.name.clone(), picture, move |_, _, cx| {
                navigator::go(Route::Person(id), cx);
            });
        }
        // It was made together with the account, which says nothing.
        if summary.kind != PlaylistKind::Liked {
            let day = Calendar::now().date(playlist.created_at);
            header = header.made(format!("{day} 创建"));
        }
        if let Some(length) = self.length(cx) {
            header = header.fact(format::length(length));
        }
        if summary.play_count > 0 {
            header = header.fact(format!("播放 {} 次", format::count(summary.play_count)));
        }

        let (label, icon) = if self.is_playing(cx) {
            ("暂停", IconName::PauseFilled)
        } else {
            ("播放全部", IconName::PlayFilled)
        };
        let is_mine = matches!(summary.kind, PlaylistKind::Liked | PlaylistKind::Own);
        let subscribe = (!is_mine).then(|| {
            let (label, icon) = if self.is_subscribed(cx) {
                ("已收藏", IconName::Check)
            } else {
                ("收藏", IconName::Plus)
            };
            Button::new("subscribe", label)
                .icon(icon)
                .locked(account::locked(Act::Keep, cx))
                .on_click(cx.listener(|this, _, _, cx| this.subscribe(cx)))
        });
        let pick = (!is_empty).then(|| {
            IconButton::new("pick", IconName::ListChecks)
                .tooltip("多选")
                .on_click(cx.listener(|this, _, _, cx| this.start_picking(cx)))
        });
        let edit = (summary.kind == PlaylistKind::Own).then(|| {
            IconButton::new("edit", IconName::Pencil)
                .tooltip("编辑歌单")
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(playlist) = this.playlist.value() {
                        dialogs::edit_playlist(playlist.clone(), cx);
                    }
                }))
        });
        header = header
            .action(
                Button::new("play-all", label)
                    .icon(icon)
                    .variant(ButtonVariant::Primary)
                    .min_width(px(102.))
                    .disabled(is_empty)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.with_songs(cx, SongList::play_all);
                    })),
            )
            .action(
                Button::new("shuffle-all", "随机播放")
                    .icon(IconName::Shuffle)
                    .disabled(is_empty)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.with_songs(cx, SongList::play_shuffled);
                    })),
            );
        if let Some(subscribe) = subscribe {
            header = header.action(subscribe);
        }
        if let Some(pick) = pick {
            header = header.action(pick);
        }
        if let Some(edit) = edit {
            header = header.action(edit);
        }
        let this = cx.entity();
        header.action(DropdownMenu::new(
            "more",
            IconButton::new("more-button", IconName::Ellipsis).tooltip("更多"),
            move |_, cx| Self::menu(&this, cx),
        ))
    }

    fn tabs(kind: PlaylistKind) -> &'static [(Tab, &'static str)] {
        // Nobody else sees the liked songs here, so there is nothing to read.
        if kind == PlaylistKind::Liked {
            &[(Tab::Songs, "歌曲"), (Tab::Details, "详情")]
        } else {
            &[
                (Tab::Songs, "歌曲"),
                (Tab::Comments, "评论"),
                (Tab::Details, "详情"),
            ]
        }
    }

    fn tab_row(&self, playlist: &Playlist, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tabs = Self::tabs(playlist.summary.kind);
        let selected = (tabs.iter()).position(|(tab, _)| *tab == self.tab);
        let count = self.count(cx);
        let mut row = Tabs::new("tabs", selected.unwrap_or(0))
            .items(tabs.iter().map(|(_, name)| *name))
            .count(0, thousands(count))
            .divider(true)
            .on_change({
                let this = cx.entity();
                move |index, _, cx| {
                    this.update(cx, |this, cx| {
                        let tab = tabs[index].0;
                        this.turn_to(tab, cx);
                    });
                }
            });
        // Once they are there they know better.
        let comments = (self.comments.as_ref())
            .and_then(|comments| comments.read(cx).count())
            .unwrap_or(playlist.comment_count);
        if comments > 0 && tabs.len() == 3 {
            row = row.count(1, format::count(comments));
        }
        if self.tab == Tab::Songs && count > 0 {
            row = row.tools(self.tools(playlist, cx));
        }
        row
    }

    fn tools(&self, playlist: &Playlist, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let filter = (playlist.summary.kind == PlaylistKind::Liked).then(|| {
            let this = cx.entity();
            let button = Button::new("filter", "筛选")
                .icon(IconName::Funnel)
                .variant(ButtonVariant::Ghost)
                .small()
                .round();
            Popover::new("filter-panel", button, move |_, _, cx| {
                this.update(cx, |this, cx| this.tag_filter(cx))
            })
        });
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .children(filter)
            .child(FindField::new("find", &self.find))
    }

    /// What one can pick tags with. They are asked for when it is first opened.
    fn tag_filter(&mut self, cx: &mut Context<Self>) -> Entity<TagPicker> {
        if let Some(filter) = &self.filter {
            return filter.picker.clone();
        }
        let picker = cx.new(|_| TagPicker::new(Vec::new(), usize::MAX));
        cx.subscribe(&picker, |this, _, _: &PickedTags, cx| this.tags_changed(cx))
            .detach();
        let entries = (self.playlist.value()).map(|it| it.entries.clone());
        let answer = (services(cx).backend()).song_tags(entries.unwrap_or_default());
        let asking = cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                let Some(filter) = &mut this.filter else {
                    return;
                };
                match answer {
                    Ok(groups) => {
                        let names = groups.iter().map(|group| PickerGroup {
                            name: group.name.clone(),
                            tags: (group.tags.iter())
                                .map(|tag| (tag.name.clone(), Some(tag.songs.len())))
                                .collect(),
                        });
                        let names = names.collect();
                        filter.picker.update(cx, |it, cx| it.set_groups(names, cx));
                        filter.groups = groups;
                    }
                    Err(error) => {
                        this.filter = None;
                        complain("没能取到标签", &error, cx);
                    }
                }
            });
        });
        self.filter = Some(TagFilter {
            picker: picker.clone(),
            groups: Vec::new(),
            _asking: asking,
        });
        picker
    }

    /// In one group any of the tags will do, of several groups each has to.
    fn tags_changed(&mut self, cx: &mut Context<Self>) {
        let (Some(filter), Some(songs)) = (&self.filter, &self.songs) else {
            return;
        };
        let picked = filter.picker.read(cx).picked();
        let within = filter.groups.iter().filter_map(|group| {
            let tags = group.tags.iter().filter(|tag| picked.contains(&tag.name));
            let songs: HashSet<SongId> = tags.flat_map(|tag| tag.songs.iter().copied()).collect();
            let is_asked = group.tags.iter().any(|tag| picked.contains(&tag.name));
            is_asked.then(|| Arc::new(songs))
        });
        let within = within.collect();
        songs.update(cx, |songs, cx| songs.keep_within(within, cx));
        cx.notify();
    }

    /// The tags that are picked, over the list.
    fn picked_tags(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let picker = &self.filter.as_ref()?.picker;
        let picked = picker.read(cx).picked().to_vec();
        if picked.is_empty() {
            return None;
        }
        let found = self.songs.as_ref()?.read(cx).found();
        let theme = cx.theme();
        let text = theme.text;
        let chips = picked.into_iter().map(|tag| {
            let (name, picker) = (SharedString::from(tag.clone()), picker.clone());
            Chip::new(name.clone(), name)
                .chosen(true)
                .removable()
                .on_click(move |_, _, cx| picker.update(cx, |it, cx| it.toggle(&tag, cx)))
        });
        let clear = picker.clone();
        let row = div()
            .pt(px(4.))
            .pb(px(10.))
            .px(px(metrics::GUTTER))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .text_size(theme.text_small)
            .text_color(theme.text_tertiary)
            .children(chips)
            .child(div().ml(px(4.)).child(format!("{} 首", thousands(found))))
            .child(div().flex_1())
            .child(
                div()
                    .id("clear-tags")
                    .cursor_pointer()
                    .text_color(theme.text_secondary)
                    .hover(move |style| style.text_color(text).underline())
                    .on_click(move |_, _, cx| clear.update(cx, |it, cx| it.clear(cx)))
                    .child("清除筛选"),
            );
        Some(row.into_any_element())
    }

    fn nothing(kind: PlaylistKind) -> Message {
        let home = || {
            Button::new("home", "去首页看看").on_click(|_, _, cx| navigator::go(Route::Home, cx))
        };
        match kind {
            PlaylistKind::Liked => Message::new(IconName::Heart, "还没有喜欢的歌")
                .text("点歌曲旁边的心，就会收在这里")
                .action(home()),
            PlaylistKind::Own => Message::new(IconName::ListMusic, "歌单还是空的")
                .text("在任何一首歌的菜单里选「收藏到歌单」，就会出现在这里")
                .action(home()),
            PlaylistKind::Subscribed | PlaylistKind::Other => {
                Message::new(IconName::ListMusic, "歌单还是空的").text("创建者还没有放歌进来")
            }
        }
    }

    /// What stands there when it could not be had.
    fn failure(&self, error: &lapis_model::Error, cx: &mut Context<Self>) -> Message {
        let this = cx.entity().downgrade();
        let retry = move |_: &mut Window, cx: &mut App| {
            let _ = this.update(cx, |this, cx| this.load(cx));
        };
        match error.kind {
            ErrorKind::NotFound | ErrorKind::Denied => {
                Message::new(IconName::ListMusic, "这个歌单不在了")
                    .text("它可能已经被删除，或者只有创建者自己能看到")
                    .action(Button::new("back", "回去").on_click(|_, _, cx| {
                        if let Some(navigator) = navigator::installed(cx) {
                            navigator.update(cx, |it, cx| it.go_back(cx));
                        }
                    }))
                    .page()
            }
            ErrorKind::Offline => Message::new(IconName::WifiOff, "没有网络")
                .text("下载好的歌和本地音乐还能听")
                .action(
                    Button::new("local", "看看本地与下载")
                        .on_click(|_, _, cx| navigator::go(Route::Local, cx)),
                )
                .action(
                    Button::new("retry", "重试")
                        .icon(IconName::RotateCw)
                        .on_click(move |_, window, cx| retry(window, cx)),
                )
                .page(),
            _ => super::failure(error, retry),
        }
    }

    /// What is in the chosen tab.
    fn body(
        &mut self,
        playlist: &Playlist,
        songs: Entity<SongList>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let come = self.turned.map_or(1., |at| {
            motion::since(at, COME, motion::EMPHASIZED_OUT, window, cx)
        });
        let body = match self.tab {
            Tab::Songs => div().children(self.picked_tags(cx)).child(songs),
            Tab::Comments => {
                let id = self.id;
                let comments = (self.comments)
                    .get_or_insert_with(|| {
                        let comments = cx.new(|cx| Comments::new(Thread::Playlist(id), window, cx));
                        cx.observe(&comments, |_, _, cx| cx.notify()).detach();
                        comments
                    })
                    .clone();
                let page =
                    window.viewport_size().width - px(metrics::PAGE_LEFT) - PageRoom::get(cx).right;
                let width = page.min(px(760.)) - px(2. * metrics::GUTTER);
                comments.update(cx, |comments, _| comments.set_width(width));
                div()
                    .max_w(px(760.))
                    .pt(px(4.))
                    .px(px(metrics::GUTTER))
                    .child(comments)
            }
            Tab::Details => {
                let details = (self.details)
                    .get_or_insert_with(|| {
                        cx.new(|cx| Details::new(playlist.clone(), Some(songs), cx))
                    })
                    .clone();
                div().child(details)
            }
        };
        if come >= 1. {
            return body.into_any_element();
        }
        body.relative()
            .top(px(BELOW * (1. - come)))
            .opacity(come)
            .into_any_element()
    }
}

/// Says which songs went.
fn taken(gone: &Gone, word: &str) -> Toast {
    match (&*gone.songs, &gone.title) {
        ([_], Some(title)) => Toast::new(format!("{word}《{title}》")),
        (songs, _) => Toast::new(format!("{word} {} 首歌", songs.len())),
    }
}

fn complain(title: &'static str, error: &lapis_model::Error, cx: &mut App) {
    let failed = Toast::new(title).description(words::trouble(error));
    toast(cx, failed.tone(ToastTone::Error));
}

impl Page for PlaylistPage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn headline(this: &Entity<Self>, window: &mut Window, cx: &mut App) -> Option<Headline> {
        let summary = this.read(cx).playlist.value()?.summary.clone();
        let cover = artwork::cover(
            &summary.artwork,
            summary.id.0,
            px(HEADLINE_COVER),
            window,
            cx,
        );
        let page = this.clone();
        Some(Headline {
            title: summary.title.into(),
            cover,
            playing: this.read(cx).is_playing(cx),
            play: Some(Rc::new(move |_, cx| {
                page.update(cx, |page, cx| page.with_songs(cx, SongList::play_all));
            })),
        })
    }

    fn show_playing(this: &Entity<Self>, cx: &mut App) {
        this.update(cx, |this, cx| {
            this.turn_to(Tab::Songs, cx);
            match &this.songs {
                Some(songs) => songs.read(cx).show_playing(cx),
                None => this.shows_playing = true,
            }
        });
    }
}

impl Render for PlaylistPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = PageFrame::new(("playlist", self.id.0), &self.scroll);
        let playlist = self.playlist.value().cloned();
        let page = match (playlist, self.songs.clone()) {
            (Some(playlist), Some(songs)) => {
                let summary = &playlist.summary;
                let tint = artwork::palette(&summary.artwork, summary.id.0, cx)
                    .map(|palette| palette.vibrant);
                let frame = frame.tint(tint).child(self.header(&playlist, window, cx));
                if songs.read(cx).is_empty() {
                    frame.child(Self::nothing(summary.kind))
                } else {
                    let mut frame = frame
                        .child(section().child(self.tab_row(&playlist, cx)))
                        .child(self.body(&playlist, songs.clone(), window, cx));
                    if self.tab == Tab::Songs {
                        frame = frame.guide(songs.read(cx).guide(cx));
                    }
                    for floating in SongList::above(&songs, window, cx) {
                        frame = frame.above(floating);
                    }
                    frame
                }
            }
            _ => match self.playlist.phase() {
                Phase::Failed(error) => {
                    let error = error.clone();
                    frame.child(self.failure(&error, cx))
                }
                _ => frame
                    .child(PageHeader::loading(window, cx))
                    .child(
                        section().child(
                            Tabs::new("tabs", 0)
                                .items(["歌曲", "评论", "详情"])
                                .divider(true),
                        ),
                    )
                    .child(TrackTable::new(
                        "pending",
                        PENDING,
                        &self.scroll,
                        |index, _, _| TrackRow::loading(index, index),
                    )),
            },
        };
        ComponentUse::new(&META).tag(page)
    }
}

fn section() -> gpui::Div {
    div().px(px(metrics::GUTTER)).pb(px(8.))
}
