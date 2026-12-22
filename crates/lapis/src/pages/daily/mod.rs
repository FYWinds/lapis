//! Today's songs: what day it is, and the list with why each of them was
//! chosen. One that is not liked is exchanged on the spot.

mod date;

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, AppContext as _, Context, Entity, FontWeight, IntoElement, Render, Task, Window, div,
    prelude::*, px, relative,
};
use jiff::civil::Date;
use lapis_model::{
    DailySong, DislikeReason, Origin, PlaylistId, PlaylistSummary, Scene, Song, SongId, Track,
};
use lapis_player::queue::{Candidate, Source};
use lapis_store::Pin;
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, ComponentMeta, ComponentUse, CoverArt, DropdownMenu,
    IconButton, IconName, Menu, MenuItem, Message, PageFrame, PageRoom, PageScroll, Skeleton,
    Toast, ToastTone, TrackColumn, TrackRow, TrackTable, component_meta, format, metrics,
    refresh_menu, toast,
};

use self::date::Number;
use crate::account::{self, Act};
use crate::asked::Asked;
use crate::navigator::{Headline, Page};
use crate::playback::Turned;
use crate::route::Route;
use crate::services::services;
use crate::song_list::{Entry, ListSpec, SongList};
use crate::{
    arrangement, days, dialogs, login, navigator, network, pages, roaming, song_actions, words,
};

static META: ComponentMeta = component_meta!("DailyPage");

/// Rows drawn while nothing is known.
const PENDING: usize = 10;
/// A page narrower than this has a smaller day.
const NARROW: f32 = 620.;

type Reasons = Entity<Asked<Vec<DislikeReason>>>;

pub struct DailyPage {
    day: Date,
    daily: Entity<Asked<Vec<DailySong>>>,
    /// As they are on screen: what is exchanged is in here first.
    songs: Vec<DailySong>,
    list: Option<Entity<SongList>>,
    reasons: HashMap<SongId, Reasons>,
    drawing: Task<()>,
    /// What the day was last drawn for.
    drawn: Option<(Number, f32)>,
    scroll: PageScroll,
}

fn source() -> Source {
    Source {
        origin: Origin::Daily,
        name: "每日推荐".into(),
        scene: Scene::Daily,
    }
}

impl DailyPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let (playback, library) = {
            let services = services(cx);
            (services.playback.clone(), services.library.clone())
        };
        cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify())
            .detach();
        // Whether they were saved, and the playlist is still there.
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        if let Some(navigator) = navigator::installed(cx) {
            cx.observe(&navigator, |this, navigator, cx| {
                // Whoever comes back finds the songs of the new day.
                let is_here = navigator.read(cx).current().scroll == this.scroll;
                if is_here && this.day != days::day() {
                    this.begin(cx);
                }
            })
            .detach();
        }
        let mut this = Self {
            day: days::day(),
            daily: cx.new(days::songs),
            songs: Vec::new(),
            list: None,
            reasons: HashMap::new(),
            drawing: Task::ready(()),
            drawn: None,
            scroll: PageScroll::new(),
        };
        this.follow(cx);
        this
    }

    fn begin(&mut self, cx: &mut Context<Self>) {
        self.day = days::day();
        self.daily = cx.new(days::songs);
        (self.songs, self.list, self.drawn) = (Vec::new(), None, None);
        self.follow(cx);
        cx.notify();
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        cx.observe(&self.daily, |this, daily, cx| {
            if this.daily != daily {
                return;
            }
            let songs = daily.read(cx).value().cloned();
            if let Some(songs) = songs.filter(|songs| *songs != this.songs) {
                this.show(songs, cx);
            }
            cx.notify();
        })
        .detach();
    }

    fn entry(song: &DailySong) -> Entry {
        Entry::new(Track::Song(song.song.id))
    }

    fn show(&mut self, songs: Vec<DailySong>, cx: &mut Context<Self>) {
        let known = songs.iter().map(|daily| daily.song.clone()).collect();
        let store = services(cx).songs.clone();
        store.update(cx, |store, cx| store.add(known, cx));
        let entries: Arc<[Entry]> = songs.iter().map(Self::entry).collect();
        self.songs = songs;
        self.drawn = None;
        match &self.list {
            Some(list) => list.update(cx, |list, cx| list.replace(entries, cx)),
            None => {
                let spec = Self::spec(cx);
                let list = cx.new(|cx| SongList::new(entries, spec, self.scroll.clone(), cx));
                cx.observe(&list, |_, _, cx| cx.notify()).detach();
                self.list = Some(list);
            }
        }
    }

    fn spec(cx: &mut Context<Self>) -> ListSpec {
        let mut spec = ListSpec::new(source());
        spec.columns = Rc::new(|_, _| {
            use TrackColumn::*;
            vec![Index, Cover, Title, Reason, Album, Like, Duration]
        });
        let (page, about) = (cx.entity().downgrade(), cx.entity().downgrade());
        spec.dress = Some(Rc::new(move |row: TrackRow, track, cx| {
            let Track::Song(song) = track else {
                return row;
            };
            let reason = page.read_with(cx, |page, _| page.reason(song));
            let page = page.clone();
            row.reason(reason.ok().flatten().map(Into::into)).choice(
                "dislike",
                IconName::ThumbsDown,
                "不喜欢，换一首",
                None,
                move |_, cx| {
                    page.update(cx, |page, cx| page.choose_reason(song, cx))
                        .unwrap_or_default()
                },
            )
        }));
        spec.also = Some(Rc::new(move |picks, cx| {
            let [pick] = picks else {
                return None;
            };
            let song = pick.id()?;
            let menu = about
                .update(cx, |page, cx| page.choose_reason(song, cx))
                .ok()?;
            Some(
                MenuItem::new("不喜欢，换一首")
                    .icon(IconName::ThumbsDown)
                    .submenu(menu),
            )
        }));
        spec
    }

    fn at(&self, song: SongId) -> Option<usize> {
        self.songs.iter().position(|daily| daily.song.id == song)
    }

    fn reason(&self, song: SongId) -> Option<Arc<str>> {
        self.songs[self.at(song)?].reason.clone()
    }

    // Another one instead.

    /// The menu that asks what is wrong with a song. What can be wrong the
    /// service says, once it is asked.
    fn choose_reason(&mut self, song: SongId, cx: &mut Context<Self>) -> Menu {
        let reasons = self.reasons.entry(song).or_insert_with(|| {
            let ask = move |service: &dyn lapis_model::Backend| service.daily_dislike_reasons(song);
            let reasons = cx.new(|cx| Asked::fleeting(ask, cx));
            cx.observe(&reasons, |_, _, cx| {
                cx.defer(|cx| navigator::in_window(cx, refresh_menu));
            })
            .detach();
            reasons
        });
        let page = cx.entity().downgrade();
        let choose = move |reason, cx: &mut App| {
            let _ = page.update(cx, |page, cx| page.dislike(song, reason, cx));
        };
        roaming::reasons_menu(reasons, choose, cx)
    }

    fn dislike(&mut self, song: SongId, reason: DislikeReason, cx: &mut Context<Self>) {
        let Some(at) = self.at(song) else {
            return;
        };
        let old = self.songs[at].clone();
        let backend = services(cx).backend();
        let answer = backend.dislike_daily(song, old.alg.clone(), reason.clone());
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                network::heard(&answer, cx);
                match answer {
                    Ok(Some(new)) => {
                        let said = format!("换成了《{}》", new.song.title);
                        this.exchange(&old, new.clone(), cx);
                        let said = Toast::new(said).icon(IconName::RefreshCw);
                        this.offer_undo(said, old, Some(new), reason, cx);
                    }
                    Ok(None) => {
                        let said = format!("拿掉了《{}》", old.song.title);
                        this.take_out(old.song.id, cx);
                        let said = Toast::new(said).icon(IconName::ThumbsDown);
                        this.offer_undo(said, old, None, reason, cx);
                    }
                    Err(error) => {
                        let failed = Toast::new("没能换一首").tone(ToastTone::Error);
                        toast(cx, failed.description(words::trouble(&error)));
                    }
                }
            });
        })
        .detach();
    }

    fn offer_undo(
        &self,
        said: Toast,
        old: DailySong,
        new: Option<DailySong>,
        reason: DislikeReason,
        cx: &mut Context<Self>,
    ) {
        if !reason.undoable {
            return toast(cx, said);
        }
        let page = cx.entity().downgrade();
        let back = move |_: &mut Window, cx: &mut App| {
            let undone = services(cx)
                .backend()
                .undo_dislike(old.song.id, reason.clone());
            let (page, old, new) = (page.clone(), old.clone(), new.clone());
            cx.spawn(async move |cx| {
                let undone = undone.await;
                cx.update(|cx| match undone {
                    Ok(()) => {
                        let _ = page.update(cx, |page, cx| match &new {
                            Some(new) => page.exchange(new, old, cx),
                            None => page.put_back(old, cx),
                        });
                    }
                    Err(error) => {
                        let failed = Toast::new("没能撤销").tone(ToastTone::Error);
                        toast(cx, failed.description(words::trouble(&error)));
                    }
                });
            })
            .detach();
        };
        toast(cx, said.action("撤销", back));
    }

    /// One song takes the place of another here, in what is kept of today, and
    /// in the queue where that comes from here.
    fn exchange(&mut self, old: &DailySong, new: DailySong, cx: &mut Context<Self>) {
        let Some(at) = self.at(old.song.id) else {
            return;
        };
        let store = services(cx).songs.clone();
        store.update(cx, |store, cx| store.add(vec![new.song.clone()], cx));
        self.songs[at] = new.clone();
        self.keep(cx);
        let old = Track::Song(old.song.id);
        if let Some(list) = &self.list {
            list.update(cx, |list, cx| list.exchange(old, Self::entry(&new), cx));
        }
        let is_from_here = services(cx).playback.read(cx).is_from(Origin::Daily);
        if is_from_here {
            let player = services(cx).engine.player();
            player.replace(old, Candidate::from(&new.song));
        }
        cx.notify();
    }

    fn take_out(&mut self, song: SongId, cx: &mut Context<Self>) {
        self.songs.retain(|daily| daily.song.id != song);
        self.renew(cx);
    }

    fn put_back(&mut self, song: DailySong, cx: &mut Context<Self>) {
        self.songs.push(song);
        self.renew(cx);
    }

    fn renew(&mut self, cx: &mut Context<Self>) {
        self.keep(cx);
        let entries = self.songs.iter().map(Self::entry).collect();
        if let Some(list) = &self.list {
            list.update(cx, |list, cx| list.renew(entries, true, cx));
        }
        cx.notify();
    }

    fn keep(&self, cx: &mut Context<Self>) {
        let songs = self.songs.clone();
        self.daily
            .update(cx, |daily, cx| daily.change(|kept| *kept = songs, cx));
    }

    // What the header offers.

    fn with_list(&self, cx: &mut App, act: impl FnOnce(&SongList, &mut App)) {
        if let Some(list) = self.list.clone() {
            list.update(cx, |list, cx| act(list, cx));
        }
    }

    fn pick(&self, cx: &mut App) {
        if let Some(list) = self.list.clone() {
            list.update(cx, |list, cx| {
                if list.is_picking() {
                    list.drop_picks(cx);
                } else {
                    list.start_picking(cx);
                }
            });
        }
    }

    fn name(&self) -> String {
        format!("{}的推荐", days::date(self.day))
    }

    /// The playlist they were saved to today.
    fn saved(&self, cx: &App) -> Option<PlaylistId> {
        let name = self.name();
        let mut own = services(cx).library.read(cx).own_playlists();
        own.find(|playlist| *playlist.title == *name)
            .map(|playlist| playlist.id)
    }

    fn save(&self, cx: &mut App) {
        if let Some(id) = self.saved(cx) {
            return navigator::go(Route::Playlist(id), cx);
        }
        let songs = self.songs.iter().map(|daily| daily.song.id).collect();
        dialogs::save_as(&self.name(), songs, |_: PlaylistSummary, _| {}, cx);
    }

    fn menu(this: &Entity<Self>, cx: &App) -> Menu {
        let (pick, all, keep) = (this.clone(), this.clone(), this.clone());
        Menu::new()
            .item(arrangement::pin_item(Pin::Daily, "每日推荐".into(), cx))
            .item(
                MenuItem::new("多选")
                    .icon(IconName::ListChecks)
                    .on_select(move |_, cx| {
                        let page = pick.clone();
                        page.update(cx, |page, cx| page.pick(cx));
                    }),
            )
            .item(
                MenuItem::new("下载全部")
                    .icon(IconName::Download)
                    .on_select(move |_, cx| {
                        let songs = all.read(cx).songs.iter();
                        let songs = songs.map(|daily| Arc::new(daily.song.clone()));
                        let plays = |song: &Arc<Song>| {
                            song.access.play == lapis_model::Playability::Playable
                        };
                        song_actions::download(songs.filter(plays).collect(), cx);
                    }),
            )
            .item(
                account::needs_account(MenuItem::new("加到已有的歌单").icon(IconName::ListEnd), cx)
                    .on_select(move |_, cx| {
                        let songs = keep.read(cx).songs.iter();
                        let songs = songs.map(|daily| daily.song.id).collect();
                        dialogs::collect(songs, cx);
                    }),
            )
    }

    // Drawing.

    fn number(&mut self, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let (size, above, below, left) = if narrow(window, cx) {
            (148., 28., 12., 6.)
        } else {
            (236., 48., 20., 8.)
        };
        let number = Number::new(self.day.day(), size, window, cx);
        let scale = window.scale_factor();
        let songs: Vec<&Song> = self.songs.iter().map(|daily| &daily.song).collect();
        let picture = date::made(&number, &songs, scale, cx);
        let of = Some((number.clone(), scale));
        if picture.is_none() && !songs.is_empty() && self.drawn != of {
            self.drawing = date::make(number.clone(), &songs, scale, cx);
            self.drawn = of;
        }
        // Its foot stands where the buttons do, and it is as tall as a cover.
        div()
            .relative()
            .flex_none()
            .w(px(number.width - left + 6.))
            .h(px(size - above - below))
            .child(
                number
                    .draw(picture, cx)
                    .absolute()
                    .top(px(-above))
                    .left(px(-left)),
            )
    }

    fn header(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let number = self.number(window, cx);
        let narrow = narrow(window, cx);
        let theme = cx.theme();
        let when = div()
            .text_size(theme.text_emphasis)
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.text_secondary)
            .child(format!(
                "{} 月，{}",
                self.day.month(),
                days::weekday(self.day)
            ));
        let title = div()
            .relative()
            .text_size(theme.text_display)
            .line_height(relative(1.3))
            .font_weight(FontWeight::BOLD)
            .child(self.scroll.title_marker())
            .child("每日推荐");
        let words = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(5.))
            .line_height(relative(1.4))
            .child(when)
            .child(title);
        let words = if !self.songs.is_empty() {
            let length: Duration = self.songs.iter().map(|daily| daily.song.duration).sum();
            let facts = div()
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .child(format!(
                    "{} 首 · {}",
                    self.songs.len(),
                    format::length(length)
                ));
            words.child(facts).child(self.actions(narrow, cx))
        } else if self.daily.read(cx).load().error().is_none()
            && self.daily.read(cx).value().is_none()
        {
            let button = || Skeleton::new().w(px(102.)).h(px(32.)).rounded(px(8.));
            words
                .child(
                    div()
                        .h(px(17.))
                        .flex()
                        .items_center()
                        .child(Skeleton::new().w(px(130.)).h(px(9.)).rounded_full()),
                )
                .child(
                    div()
                        .pt(px(8.))
                        .flex()
                        .gap(px(8.))
                        .child(button())
                        .child(button()),
                )
        } else {
            words
        };
        div()
            .px(px(metrics::GUTTER))
            .pt(px(18.))
            .pb(px(22.))
            .flex()
            .items_end()
            .gap(px(if narrow { 16. } else { 28. }))
            .child(number)
            .child(words)
    }

    fn actions(&self, narrow: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let playback = services(cx).playback.read(cx);
        let is_playing = playback.is_from(Origin::Daily) && playback.is_playing();
        let (label, icon) = if is_playing {
            ("暂停", IconName::PauseFilled)
        } else {
            ("播放全部", IconName::PlayFilled)
        };
        let (save, mark) = match self.saved(cx) {
            Some(_) => ("已存成歌单", IconName::Check),
            None => ("存成歌单", IconName::ListPlus),
        };
        let this = cx.entity();
        let pick = (!narrow).then(|| {
            // It is in the menu as well.
            IconButton::new("pick", IconName::ListChecks)
                .tooltip("多选")
                .on_click(cx.listener(|this, _, _, cx| this.pick(cx)))
        });
        div()
            .pt(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                Button::new("play-all", label)
                    .icon(icon)
                    .variant(ButtonVariant::Primary)
                    .min_width(px(102.))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.with_list(cx, SongList::play_all);
                    })),
            )
            .child(
                Button::new("shuffle-all", "随机播放")
                    .icon(IconName::Shuffle)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.with_list(cx, SongList::play_shuffled);
                    })),
            )
            .child(
                Button::new("save", save)
                    .icon(mark)
                    .locked(account::locked(Act::Keep, cx))
                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
            )
            .children(pick)
            .child(DropdownMenu::new(
                "more",
                IconButton::new("more-button", IconName::Ellipsis).tooltip("更多"),
                move |_, cx| Self::menu(&this, cx),
            ))
    }

    /// In place of the list.
    fn message(&self, cx: &App) -> Option<Message> {
        if !account::is_signed_in(cx) {
            return Some(
                Message::new(IconName::CircleUser, "登录后才能看到")
                    .text("每天三十首，按你听过的歌来挑")
                    .page()
                    .action(
                        Button::new("sign-in", "登录")
                            .icon(IconName::User)
                            .variant(ButtonVariant::Primary)
                            .on_click(|_, _, cx| login::open(cx)),
                    ),
            );
        }
        let load = self.daily.read(cx).load();
        let daily = self.daily.clone();
        let again = move |_: &mut Window, cx: &mut App| {
            daily.update(cx, |daily, cx| daily.again(cx));
        };
        if load.value().is_some_and(Vec::is_empty) {
            return Some(
                Message::new(IconName::CalendarDays, "今天的推荐还没有来")
                    .text("过一会儿再看，或者先随便听听")
                    .page()
                    .action(
                        Button::new("roam", "去私人漫游")
                            .icon(IconName::Radio)
                            .variant(ButtonVariant::Primary)
                            .on_click(|_, _, cx| navigator::go(Route::Roam, cx)),
                    )
                    .action(pages::retry(again)),
            );
        }
        match (load.value(), load.error()) {
            (None, Some(error)) => Some(pages::failure(error, again)),
            _ => None,
        }
    }
}

fn narrow(window: &Window, cx: &App) -> bool {
    let page = window.viewport_size().width - px(metrics::PAGE_LEFT) - PageRoom::get(cx).right;
    page <= px(NARROW)
}

impl Page for DailyPage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn headline(this: &Entity<Self>, _: &mut Window, cx: &mut App) -> Option<Headline> {
        let playback = services(cx).playback.read(cx);
        let playing = playback.is_from(Origin::Daily) && playback.is_playing();
        let has_songs = !this.read(cx).songs.is_empty();
        let page = this.clone();
        Some(Headline {
            title: "每日推荐".into(),
            cover: CoverArt::default(),
            playing,
            play: has_songs.then(|| {
                Rc::new(move |_: &mut Window, cx: &mut App| {
                    let page = page.clone();
                    page.update(cx, |page, cx| page.with_list(cx, SongList::play_all));
                }) as Rc<dyn Fn(&mut Window, &mut App)>
            }),
        })
    }

    fn show_playing(this: &Entity<Self>, cx: &mut App) {
        this.update(cx, |this, cx| {
            if let Some(list) = &this.list {
                list.read(cx).show_playing(cx);
            }
        });
    }
}

impl Render for DailyPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let usage = ComponentUse::new(&META);
        let mut frame = PageFrame::new("daily", &self.scroll).child(self.header(window, cx));
        let list = self.list.clone().filter(|_| !self.songs.is_empty());
        if let Some(message) = self.message(cx) {
            frame = frame.child(message);
        } else if let Some(list) = list {
            frame = frame.guide(list.read(cx).guide(cx)).child(list.clone());
            for floating in SongList::above(&list, window, cx) {
                frame = frame.above(floating);
            }
        } else {
            frame = frame.child(TrackTable::new(
                "pending",
                PENDING,
                &self.scroll,
                |at, _, _| TrackRow::loading(at, at),
            ));
        }
        usage.tag(div().size_full().child(frame))
    }
}
