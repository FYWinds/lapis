//! The daily songs of earlier days, with a tab for each day. The service only
//! offers them to members.

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use gpui::{
    App, Context, Div, Entity, IntoElement, Render, SharedString, Window, div, prelude::*, px,
};
use jiff::civil::Date;
use lapis_model::{DailySong, MetIn, Origin};
use lapis_player::queue::Source;
use lapis_store::Pin;
use lapis_ui::{
    Button, ComponentMeta, ComponentUse, IconName, Message, PageFrame, PageScroll, Skeleton, Tabs,
    component_meta,
};

use super::date::DayNumber;
use super::shown::{DailySongs, Shown, heading, is_narrow};
use crate::data::asked::Asked;
use crate::data::days;
use crate::pages::common;
use crate::pages::part::{self, Stand};
use crate::services::services;
use crate::shell::account;
use crate::shell::navigator::{self, Headline, Page};
use crate::shell::route::Route;
use crate::text::{self, daily_past as words};

static META: ComponentMeta = component_meta!("PastDailyPage");

/// With more tabs than this, the row can be scrolled.
const TABS: usize = 6;

pub struct PastPage {
    /// The days to choose from. `None` if the account may not see any, because
    /// nothing is requested then.
    days: Option<Entity<Asked<Vec<Date>>>>,
    /// When the days were requested.
    asked_on: Date,
    /// The selected day.
    day: Option<Date>,
    /// A day to select once the days are known, if it is one of them.
    wanted: Option<Date>,
    /// The songs of all days that have been selected.
    daily: HashMap<Date, Entity<Asked<Vec<DailySong>>>>,
    shown: Shown,
    number: DayNumber,
    scroll: PageScroll,
}

impl PastPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let scroll = PageScroll::new();
        Self {
            days: days::offers_past(cx).then(|| common::ask(days::past_days, Self::look, cx)),
            asked_on: days::day(),
            day: None,
            wanted: None,
            daily: HashMap::new(),
            shown: Shown::new(&scroll, cx),
            number: DayNumber::new(),
            scroll,
        }
    }

    /// Called when a request has made progress.
    fn look(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        if let Some(days) = &self.days {
            let days = days.read(cx);
            // The cached days lack the latest one, which should be selected.
            let is_outdated = days.is_old() && days.load().is_loading();
            if let Some(all) = days.value().filter(|_| !is_outdated) {
                let is_listed = |day: &Date| all.contains(day);
                let wanted = self.wanted.take().filter(is_listed);
                let day = wanted.or(self.day.filter(is_listed));
                match day.or(all.first().copied()) {
                    Some(day) => self.select(day, cx),
                    None => {
                        self.day = None;
                        self.shown.clear();
                    }
                }
            }
        }
        self.show_day(cx);
    }

    /// Shows the songs of a day. They are requested when it is first selected.
    fn select(&mut self, day: Date, cx: &mut Context<Self>) {
        if self.day == Some(day) {
            return;
        }
        self.day = Some(day);
        self.shown.clear();
        self.number.renew();
        if let Entry::Vacant(empty) = self.daily.entry(day) {
            empty.insert(common::ask(|cx| days::past(day, cx), Self::look, cx));
        }
        self.show_day(cx);
        cx.notify();
    }

    fn songs(&self) -> Option<&Entity<Asked<Vec<DailySong>>>> {
        self.daily.get(&self.day?)
    }

    fn show_day(&mut self, cx: &mut Context<Self>) {
        let songs = self.songs().and_then(|songs| songs.read(cx).value());
        let songs = songs.filter(|songs| **songs != self.shown.songs);
        if let Some(songs) = songs.cloned() {
            self.number.renew();
            self.show(songs, cx);
        }
    }

    // Rendering.

    fn top(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let is_narrow = is_narrow(window, cx);
        let waits_for_days = self.is_waiting_for_days(cx);
        let songs = &self.shown.songs;
        let number = match self.day {
            Some(day) => Some(self.number.draw(day, songs, is_narrow, window, cx)),
            None => waits_for_days.then(|| DayNumber::pending(is_narrow)),
        };
        let when = match self.day {
            Some(day) => text::daily::month(day.month(), days::weekday(day)),
            None => words::about().to_owned(),
        };
        let heading = heading(when, text::common::past_daily(), &self.scroll, cx);
        let songs = self.songs().map(|songs| Stand::of(songs, cx));
        let waits = waits_for_days || songs.is_some_and(|songs| songs.is_coming());
        self.header(number, heading, waits, window, cx)
    }

    /// Whether the days have been requested and there are none to show yet.
    fn is_waiting_for_days(&self, cx: &App) -> bool {
        let load = self.days.as_ref().map(|days| days.read(cx).load());
        load.is_some_and(|load| {
            let is_empty = load.value().is_some_and(Vec::is_empty);
            self.day.is_none() && load.error().is_none() && !is_empty
        })
    }

    /// The days, or placeholders for them.
    fn tabs(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        if self.is_waiting_for_days(cx) {
            let bars = [0; 4].map(|_| Skeleton::bar(px(92.), px(11.)));
            let row = div().h(px(44.)).flex().items_center().gap(px(14.));
            return Some(common::section().child(row.children(bars)));
        }
        let (day, load) = (self.day?, self.days.as_ref()?.read(cx).load());
        let all = load.value().map_or(&[][..], Vec::as_slice);
        if !all.contains(&day) {
            return None;
        }
        let items = all.iter().map(|&day| {
            let label = format!("{} {}", days::date(day), days::short_weekday(day));
            (day, label)
        });
        let this = cx.entity();
        let tabs = Tabs::new("days", day)
            .items(items)
            .tight(is_narrow(window, cx) || all.len() > TABS)
            .divider(true)
            .on_change(move |day, _, cx| this.update(cx, |this, cx| this.select(day, cx)));
        Some(common::section().child(tabs))
    }

    /// The message shown instead of the list.
    fn message(&self, cx: &App) -> Option<Message> {
        if !account::is_signed_in(cx) {
            return Some(common::signed_out(words::signed_out()).block());
        }
        let today = || {
            Button::new("today", words::see_today())
                .icon(IconName::CalendarDays)
                .on_click(|_, _, cx| navigator::go(Route::Daily, cx))
        };
        let Some(days) = &self.days else {
            let message = Message::new(IconName::Lock, words::members_only());
            let message = message.text(words::members_only_hint());
            return Some(message.action(today()));
        };
        let load = days.read(cx).load();
        if load.value().is_some_and(Vec::is_empty) && !load.is_loading() {
            let message = Message::new(IconName::History, words::no_days());
            return Some(message.text(words::no_days_hint()).action(today()));
        }
        if let (None, Some(error)) = (load.value(), load.error()) {
            let again = part::again(days.clone());
            let message = common::failure(error, move |_, cx| again(cx));
            return Some(message.block());
        }
        let songs = self.songs()?;
        let load = songs.read(cx).load();
        let again = part::again(songs.clone());
        let again = move |_: &mut Window, cx: &mut App| again(cx);
        if load.value().is_some_and(Vec::is_empty) {
            let message = Message::new(IconName::CalendarDays, words::no_songs());
            return Some(message.action(common::retry(again)));
        }
        match (load.value(), load.error()) {
            (None, Some(error)) => Some(common::failure(error, again).block()),
            _ => None,
        }
    }
}

impl DailySongs for PastPage {
    const PIN: Pin = Pin::PastDaily;
    const MET: MetIn = MetIn::Listed;

    fn name() -> &'static str {
        text::common::past_daily()
    }

    fn dislike_label() -> &'static str {
        text::common::dislike()
    }

    fn shown(&self) -> &Shown {
        &self.shown
    }

    fn shown_mut(&mut self) -> &mut Shown {
        &mut self.shown
    }

    fn source(&self) -> Source {
        days::past_source(self.day.unwrap_or_default())
    }

    /// The same name as on the day itself, when the songs may have been saved.
    fn playlist_name(&self) -> String {
        text::daily::playlist_name(days::date(self.day.unwrap_or_default()))
    }
}

impl Page for PastPage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn returned(this: &Entity<Self>, cx: &mut App) {
        this.update(cx, |this, cx| {
            if let Some(days) = this.days.clone().filter(|_| this.asked_on != days::day()) {
                this.asked_on = days::day();
                days.update(cx, |days, cx| days.again(cx));
            }
        });
    }

    fn headline(this: &Entity<Self>, _: &mut Window, cx: &mut App) -> Option<Headline> {
        let this = this.read(cx);
        let title: SharedString = match this.day {
            Some(_) => this.source().name.into(),
            None => Self::name().into(),
        };
        Some(this.shown.headline(title, cx))
    }

    fn show_playing(this: &Entity<Self>, cx: &mut App) {
        let source = services(cx).playback.read(cx).snapshot().queue.source();
        let Some(Origin::PastDaily(day)) = source.map(|source| source.origin) else {
            return;
        };
        this.update(cx, |this, cx| {
            if this.days.is_some() {
                this.wanted = Some(day);
                this.look(cx);
                this.shown.listing.show_playing(cx);
            }
        });
    }
}

impl Render for PastPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let usage = ComponentUse::new(&META);
        let frame = PageFrame::new("past-daily", &self.scroll)
            .child(self.top(window, cx))
            .children(self.tabs(window, cx));
        let frame = match self.message(cx) {
            Some(message) => frame.child(message),
            None => self.shown.rows(frame, &self.scroll, window, cx),
        };
        usage.tag(div().size_full().child(frame))
    }
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use gpui::TestAppContext;
    use lapis_fixtures::Scene;

    use super::*;
    use crate::made_up::{self, until};

    #[gpui::test]
    fn only_days_in_the_list_are_selected(cx: &mut TestAppContext) {
        let world = made_up::start(cx);
        let has_songs = |page: &Entity<PastPage>, cx: &App| !page.read(cx).shown.songs.is_empty();
        let page = cx.new(PastPage::new);
        until(cx, "the songs", |cx| has_songs(&page, cx));
        let days = cx.read(|cx| {
            let days = page.read(cx).days.as_ref()?.read(cx);
            days.value().cloned()
        });
        let days = days.expect("a member");
        assert_eq!(cx.read(|cx| page.read(cx).day), Some(days[0]));

        let page = cx.new(PastPage::new);
        let want = |day, cx: &mut TestAppContext| {
            page.update(cx, |page, cx| {
                page.wanted = Some(day);
                page.look(cx);
            });
        };
        let day = |cx: &App| page.read(cx).day;
        // Asked for before the list is there.
        want(days[1], cx);
        assert_eq!(cx.read(day), None);
        until(cx, "the songs", |cx| has_songs(&page, cx));
        assert_eq!(cx.read(day), Some(days[1]));
        want(Date::constant(2020, 1, 1), cx);
        assert_eq!(cx.read(day), Some(days[1]));

        world.backend.set_scene(Scene::Empty);
        page.update(cx, |page, cx| {
            let days = page.days.clone().expect("a member");
            days.update(cx, |days, cx| days.again(cx));
        });
        until(cx, "the empty list", |cx| page.read(cx).day.is_none());
        assert!(cx.read(|cx| page.read(cx).shown.songs.is_empty()));
    }
}
