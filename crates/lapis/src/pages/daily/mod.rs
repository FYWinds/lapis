//! Daily recommendations: the date, and the songs with the reason for each one.
//! A disliked song is replaced immediately.

mod date;
mod past;
mod shown;
mod style;

use gpui::{
    App, AppContext as _, Context, Div, Entity, IntoElement, Render, Window, div, prelude::*, px,
};
use jiff::civil::Date;
use lapis_model::{DailySong, DislikeReason, MetIn, Origin, SongId, Track};
use lapis_player::queue::{Candidate, Source};
use lapis_store::Pin;
use lapis_ui::{
    Button, ButtonVariant, ComponentMeta, ComponentUse, IconName, Message, PageFrame, PageScroll,
    Toast, component_meta, toast,
};

use self::date::DayNumber;
pub use self::past::PastPage;
use self::shown::{DailySongs, Shown, entry, heading, is_narrow};
pub use self::style::StylePage;
use crate::data::asked::Asked;
use crate::data::days;
use crate::pages::common;
use crate::pages::part::{self, Stand};
use crate::services::services;
use crate::shell::account;
use crate::shell::navigator;
use crate::shell::navigator::{Headline, Page};
use crate::shell::route::Route;
use crate::song_list::Moves;
use crate::{text, words};

static META: ComponentMeta = component_meta!("DailyPage");

pub struct DailyPage {
    day: Date,
    daily: Entity<Asked<Vec<DailySong>>>,
    /// Replacements are applied here first.
    shown: Shown,
    number: DayNumber,
    scroll: PageScroll,
}

impl DailyPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let scroll = PageScroll::new();
        let mut this = Self {
            day: days::day(),
            daily: cx.new(days::songs),
            shown: Shown::new(&scroll, cx),
            number: DayNumber::new(),
            scroll,
        };
        this.follow(cx);
        this
    }

    fn begin(&mut self, cx: &mut Context<Self>) {
        self.day = days::day();
        self.daily = cx.new(days::songs);
        self.shown.clear();
        self.number.renew();
        self.follow(cx);
        cx.notify();
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        cx.observe(&self.daily, |this, daily, cx| {
            if this.daily != daily {
                return;
            }
            let songs = daily.read(cx).value().cloned();
            if let Some(songs) = songs.filter(|songs| *songs != this.shown.songs) {
                this.number.renew();
                this.show(songs, cx);
            }
            cx.notify();
        })
        .detach();
    }

    // Replacing songs.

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
        let Some(at) = self.shown.at(old.song.id) else {
            return;
        };
        let store = services(cx).songs.clone();
        store.update(cx, |store, cx| store.add(vec![new.song.clone()], cx));
        self.shown.songs[at] = new.clone();
        self.keep(cx);
        let old = Track::Song(old.song.id);
        if let Some(list) = self.shown.listing.songs() {
            list.update(cx, |list, cx| list.exchange(old, entry(&new), cx));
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
        self.shown.songs.retain(|daily| daily.song.id != song);
        self.renew(cx);
    }

    fn put_back(&mut self, song: DailySong, cx: &mut Context<Self>) {
        self.shown.songs.push(song);
        self.renew(cx);
    }

    fn renew(&mut self, cx: &mut Context<Self>) {
        self.keep(cx);
        let entries = self.shown.entries();
        if let Some(list) = self.shown.listing.songs() {
            list.update(cx, |list, cx| list.renew(entries, Moves::Slide, cx));
        }
        cx.notify();
    }

    fn keep(&self, cx: &mut Context<Self>) {
        let songs = self.shown.songs.clone();
        self.daily
            .update(cx, |daily, cx| daily.change(|kept| *kept = songs, cx));
    }

    // Rendering.

    fn top(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let is_narrow = is_narrow(window, cx);
        let songs = &self.shown.songs;
        let number = self.number.draw(self.day, songs, is_narrow, window, cx);
        let when = text::daily::month(self.day.month(), days::weekday(self.day));
        let heading = heading(when, text::common::daily(), &self.scroll, cx);
        let others = Route::OTHER_DAILY.map(navigator::button);
        let heading = div()
            .flex()
            .flex_wrap()
            .items_end()
            .justify_between()
            .gap(px(8.))
            .child(heading)
            .child(div().flex().gap(px(8.)).children(others));
        let waits = Stand::of(&self.daily, cx).is_coming();
        self.header(Some(number), heading, waits, window, cx)
    }

    /// The message shown instead of the list.
    fn message(&self, cx: &App) -> Option<Message> {
        if !account::is_signed_in(cx) {
            return Some(common::signed_out(text::daily::signed_out()).block());
        }
        let load = self.daily.read(cx).load();
        let again = part::again(self.daily.clone());
        let again = move |_: &mut Window, cx: &mut App| again(cx);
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

impl DailySongs for DailyPage {
    const PIN: Pin = Pin::Daily;
    const MET: MetIn = MetIn::Daily;

    fn name() -> &'static str {
        text::common::daily()
    }

    fn dislike_label() -> &'static str {
        text::daily::exchange()
    }

    fn shown(&self) -> &Shown {
        &self.shown
    }

    fn shown_mut(&mut self) -> &mut Shown {
        &mut self.shown
    }

    fn source(&self) -> Source {
        days::source()
    }

    fn playlist_name(&self) -> String {
        text::daily::playlist_name(days::date(self.day))
    }

    /// The service answers with another song.
    fn dislike(&mut self, song: SongId, reason: DislikeReason, cx: &mut Context<Self>) {
        let Some(at) = self.shown.at(song) else {
            return;
        };
        let old = self.shown.songs[at].clone();
        let alg = old.alg.clone();
        let answer = services(cx).ask(|it| it.dislike_daily(song, Self::MET, alg, reason.clone()));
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
        Some(this.read(cx).shown.headline(text::common::daily(), cx))
    }

    fn show_playing(this: &Entity<Self>, cx: &mut App) {
        this.update(cx, |this, cx| this.shown.listing.show_playing(cx));
    }
}

impl Render for DailyPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let usage = ComponentUse::new(&META);
        let frame = PageFrame::new("daily", &self.scroll).child(self.top(window, cx));
        let frame = match self.message(cx) {
            Some(message) => frame.child(message),
            None => self.shown.rows(frame, &self.scroll, window, cx),
        };
        usage.tag(div().size_full().child(frame))
    }
}
