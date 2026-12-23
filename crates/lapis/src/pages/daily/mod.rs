//! Daily recommendations: the date, and the songs with the reason for each one.
//! A disliked song is replaced immediately.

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
    DailySong, DislikeReason, MetIn, Origin, PlaylistId, PlaylistSummary, Song, SongId, Track,
};
use lapis_player::queue::Candidate;
use lapis_store::Pin;
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, ComponentMeta, ComponentUse, CoverArt, DropdownMenu,
    IconButton, IconName, Menu, MenuItem, Message, PageFrame, PageScroll, Skeleton, Toast,
    TrackColumn, TrackRow, TrackTable, component_meta, format, metrics, page_width, toast,
};

use self::date::Number;
use crate::data::asked::Asked;
use crate::data::{arrangement, days};
use crate::pages::common;
use crate::pages::listing::{self, Listing};
use crate::playing::playback::Turned;
use crate::playing::roaming;
use crate::services::services;
use crate::shell::account::{self, Act};
use crate::shell::navigator;
use crate::shell::navigator::{Headline, Page};
use crate::shell::route::Route;
use crate::song_list::{Entry, ListSpec, Moves};
use crate::things::song_actions;
use crate::{dialogs, text, words};

static META: ComponentMeta = component_meta!("DailyPage");

/// Number of placeholder rows shown while loading.
const PENDING: usize = 10;
/// At or below this page width, the day number is smaller.
const NARROW: f32 = 620.;

pub struct DailyPage {
    day: Date,
    daily: Entity<Asked<Vec<DailySong>>>,
    /// The songs on screen. Replacements are applied here first.
    songs: Vec<DailySong>,
    listing: Listing,
    reasons: HashMap<SongId, roaming::Reasons>,
    drawing: Task<()>,
    /// The number and scale factor for which an image was last requested.
    drawn: Option<(Number, f32)>,
    scroll: PageScroll,
}

impl DailyPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let (playback, library) = {
            let services = services(cx);
            (services.playback.clone(), services.library.clone())
        };
        cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify())
            .detach();
        // The save button shows whether the playlist exists in the library.
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        let scroll = PageScroll::new();
        let mut this = Self {
            day: days::day(),
            daily: cx.new(days::songs),
            songs: Vec::new(),
            listing: Listing::new(&scroll),
            reasons: HashMap::new(),
            drawing: Task::ready(()),
            drawn: None,
            scroll,
        };
        this.follow(cx);
        this
    }

    fn begin(&mut self, cx: &mut Context<Self>) {
        self.day = days::day();
        self.daily = cx.new(days::songs);
        (self.songs, self.drawn) = (Vec::new(), None);
        self.listing.clear();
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
        let known = songs.iter().map(|daily| daily.song.clone());
        let store = services(cx).songs.clone();
        store.update(cx, |store, cx| store.add(known, cx));
        let entries: Arc<[Entry]> = songs.iter().map(Self::entry).collect();
        self.songs = songs;
        self.drawn = None;
        self.listing.show(entries, Self::spec, cx);
    }

    fn spec(cx: &mut Context<Self>) -> ListSpec {
        let mut spec = ListSpec::new(days::source());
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
                text::daily::exchange(),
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
                MenuItem::new(text::daily::exchange())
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

    // Replacing songs.

    /// The menu for choosing why the user dislikes a song. The reasons come from
    /// the service and are requested when first needed.
    fn choose_reason(&mut self, song: SongId, cx: &mut Context<Self>) -> Menu {
        let reasons = (self.reasons.entry(song))
            .or_insert_with(|| roaming::dislike_reasons(song, MetIn::Daily, cx));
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
        let answer = services(cx).ask(|it| it.dislike_daily(song, old.alg.clone(), reason.clone()));
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| match answer {
                Ok(Some(new)) => {
                    let said = text::daily::exchange_done(&new.song.title);
                    this.exchange(&old, new.clone(), cx);
                    let said = Toast::new(said).icon(IconName::RefreshCw);
                    this.offer_undo(said, old, Some(new), reason, cx);
                }
                Ok(None) => {
                    let said = text::daily::exchange_removed(&old.song.title);
                    this.take_out(old.song.id, cx);
                    let said = Toast::new(said).icon(IconName::ThumbsDown);
                    this.offer_undo(said, old, None, reason, cx);
                }
                Err(error) => {
                    toast(cx, words::failed(text::daily::exchange_failed(), &error));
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
            let undone = services(cx).ask(|it| it.undo_dislike(old.song.id, reason.clone()));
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
                        toast(cx, words::failed(text::common::not_undone(), &error));
                    }
                });
            })
            .detach();
        };
        toast(cx, said.action(text::common::undo(), back));
    }

    /// Replaces a song on the page, in the cached recommendations, and in the
    /// queue if it was started from this page.
    fn exchange(&mut self, old: &DailySong, new: DailySong, cx: &mut Context<Self>) {
        let Some(at) = self.at(old.song.id) else {
            return;
        };
        let store = services(cx).songs.clone();
        store.update(cx, |store, cx| store.add(vec![new.song.clone()], cx));
        self.songs[at] = new.clone();
        self.keep(cx);
        let old = Track::Song(old.song.id);
        if let Some(list) = self.listing.songs() {
            list.update(cx, |list, cx| list.exchange(old, Self::entry(&new), cx));
        }
        let is_from_here = services(cx)
            .playback
            .read(cx)
            .plays_from(Origin::Daily)
            .is_some();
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
        if let Some(list) = self.listing.songs() {
            list.update(cx, |list, cx| list.renew(entries, Moves::Slide, cx));
        }
        cx.notify();
    }

    fn keep(&self, cx: &mut Context<Self>) {
        let songs = self.songs.clone();
        self.daily
            .update(cx, |daily, cx| daily.change(|kept| *kept = songs, cx));
    }

    // Header actions.

    fn name(&self) -> String {
        text::daily::playlist_name(days::date(self.day))
    }

    /// The playlist to which today's songs were saved.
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
            .item(arrangement::pin_item(
                Pin::Daily,
                text::common::daily().into(),
                cx,
            ))
            .item(
                MenuItem::new(text::common::select_many())
                    .icon(IconName::ListChecks)
                    .on_select(move |_, cx| {
                        let page = pick.clone();
                        page.update(cx, |page, cx| page.listing.toggle_picking(cx));
                    }),
            )
            .item(
                MenuItem::new(text::common::download_all())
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
                account::needs_account(
                    MenuItem::new(text::daily::add_to_playlist()).icon(IconName::ListEnd),
                    cx,
                )
                .on_select(move |_, cx| {
                    let songs = keep.read(cx).songs.iter();
                    let songs = songs.map(|daily| daily.song.id).collect();
                    dialogs::collect(songs, cx);
                }),
            )
    }

    // Rendering.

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
        // The bottom aligns with the buttons, and the height matches a cover.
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
            .child(text::daily::month(
                self.day.month(),
                days::weekday(self.day),
            ));
        let title = div()
            .relative()
            .text_size(theme.text_display)
            .line_height(relative(1.3))
            .font_weight(FontWeight::BOLD)
            .child(self.scroll.title_marker())
            .child(text::common::daily());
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
                    "{} · {}",
                    text::common::songs(self.songs.len()),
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
                        .child(Skeleton::bar(px(130.), px(9.))),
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
        let (save, mark) = match self.saved(cx) {
            Some(_) => (text::daily::save_done(), IconName::Check),
            None => (text::daily::save(), IconName::ListPlus),
        };
        let this = cx.entity();
        let pick = (!narrow).then(|| {
            // This action is also in the menu.
            listing::pick_button(cx.listener(|this, _, _, cx| this.listing.toggle_picking(cx)))
        });
        div()
            .pt(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(self.listing.play_button(cx))
            .child(self.listing.shuffle_button(cx))
            .child(
                Button::new("save", save)
                    .icon(mark)
                    .locked(account::locked(Act::Keep, cx))
                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
            )
            .children(pick)
            .child(DropdownMenu::new(
                "more",
                IconButton::new("more-button", IconName::Ellipsis).tooltip(text::common::more()),
                move |_, cx| Self::menu(&this, cx),
            ))
    }

    /// The message shown instead of the list.
    fn message(&self, cx: &App) -> Option<Message> {
        if !account::is_signed_in(cx) {
            return Some(common::signed_out(text::daily::signed_out()).block());
        }
        let load = self.daily.read(cx).load();
        let daily = self.daily.clone();
        let again = move |_: &mut Window, cx: &mut App| {
            daily.update(cx, |daily, cx| daily.again(cx));
        };
        if load.value().is_some_and(Vec::is_empty) {
            return Some(
                Message::new(IconName::CalendarDays, text::daily::not_yet())
                    .text(text::daily::not_yet_hint())
                    .action(
                        Button::new("roam", text::daily::go_roaming())
                            .icon(IconName::Radio)
                            .variant(ButtonVariant::Primary)
                            .on_click(|_, _, cx| navigator::go(Route::Roam, cx)),
                    )
                    .action(common::retry(again)),
            );
        }
        match (load.value(), load.error()) {
            (None, Some(error)) => Some(common::failure(error, again).block()),
            _ => None,
        }
    }
}

fn narrow(window: &Window, cx: &App) -> bool {
    page_width(window, cx) <= px(NARROW)
}

impl Page for DailyPage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn returned(this: &Entity<Self>, cx: &mut App) {
        this.update(cx, |this, cx| {
            if this.day != days::day() {
                this.begin(cx);
            }
        });
    }

    fn headline(this: &Entity<Self>, _: &mut Window, cx: &mut App) -> Option<Headline> {
        let this = this.read(cx);
        let songs = this.listing.songs().filter(|_| !this.songs.is_empty());
        let cover = CoverArt::default();
        Some(listing::headline(
            text::common::daily(),
            cover,
            songs.cloned(),
            cx,
        ))
    }

    fn show_playing(this: &Entity<Self>, cx: &mut App) {
        this.update(cx, |this, cx| this.listing.show_playing(cx));
    }
}

impl Render for DailyPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let usage = ComponentUse::new(&META);
        let mut frame = PageFrame::new("daily", &self.scroll).child(self.header(window, cx));
        let list = self.listing.songs().filter(|_| !self.songs.is_empty());
        if let Some(message) = self.message(cx) {
            frame = frame.child(message);
        } else if let Some(list) = list {
            frame = self.listing.frame(frame.child(list.clone()), window, cx);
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
