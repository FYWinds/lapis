//! The current day and time, for content that changes daily.

use std::time::Duration;

use gpui::{App, Context};
use jiff::{
    Timestamp, ToSpan as _, ZonedDateTime,
    civil::{Date, Weekday},
    tz::TimeZone,
};
use lapis_model::{Account, DailySong, Origin, Scene, Style, StyleDaily, StyleGroup};
use lapis_player::queue::Source;
use lapis_store::CacheKey;
use lapis_ui::clock;

use crate::data::asked::{Asked, DAY, HOUR};
use crate::services::services;
use crate::text::{common, data as text};

/// The hour at which the daily songs are updated.
const MORNING: i8 = 6;

/// Short names of the weekdays, starting with Monday.
pub const WEEKDAYS: [fn() -> &'static str; 7] = [
    text::monday_short,
    text::tuesday_short,
    text::wednesday_short,
    text::thursday_short,
    text::friday_short,
    text::saturday_short,
    text::sunday_short,
];

/// The current time as it is stored, in milliseconds since the epoch.
pub fn stamp() -> i64 {
    Timestamp::now().as_millisecond()
}

pub fn now() -> ZonedDateTime {
    clock::now().to_zoned_datetime(TimeZone::system())
}

/// The day of the current daily songs. Before `MORNING` it is the previous day.
pub fn day() -> Date {
    let hours = i64::from(MORNING).hours();
    now()
        .checked_sub(hours)
        .map_or_else(|_| now().date(), |then| then.date())
}

/// When [`day`] began, in milliseconds since the epoch.
fn began() -> i64 {
    let morning = day()
        .at(MORNING, 0, 0, 0)
        .to_zoned_datetime(now().time_zone().clone());
    morning.map_or(i64::MIN, |then| then.timestamp().as_millisecond())
}

/// When each of the last `count` days began, today last, and when tomorrow does.
pub fn midnights(count: usize) -> Vec<i64> {
    let now = now();
    let (today, zone) = (now.date(), now.time_zone().clone());
    let begins = |back: i64| {
        let day = today.checked_sub(back.days()).unwrap_or(today);
        let midnight = day.at(0, 0, 0, 0).to_zoned_datetime(zone.clone());
        midnight.map_or(0, |then| then.timestamp().as_millisecond())
    };
    (0..=count as i64)
        .map(|at| begins(count as i64 - 1 - at))
        .collect()
}

/// The date of a timestamp in milliseconds since the epoch.
pub fn of(at: i64) -> Date {
    let zone = now().time_zone().clone();
    jiff::Timestamp::from_millisecond(at)
        .map_or_else(|_| Date::default(), |at| at.to_zoned_datetime(zone).date())
}

/// `12 月 22 日`.
pub fn date(day: Date) -> String {
    text::date(day.month(), day.day())
}

/// `星期二`.
pub fn weekday(day: Date) -> String {
    match day.weekday() {
        Weekday::Monday => text::monday(),
        Weekday::Tuesday => text::tuesday(),
        Weekday::Wednesday => text::wednesday(),
        Weekday::Thursday => text::thursday(),
        Weekday::Friday => text::friday(),
        Weekday::Saturday => text::saturday(),
        Weekday::Sunday => text::sunday(),
    }
    .to_owned()
}

/// `周二`.
pub fn short_weekday(day: Date) -> &'static str {
    match day.weekday() {
        Weekday::Monday => text::monday_medium(),
        Weekday::Tuesday => text::tuesday_medium(),
        Weekday::Wednesday => text::wednesday_medium(),
        Weekday::Thursday => text::thursday_medium(),
        Weekday::Friday => text::friday_medium(),
        Weekday::Saturday => text::saturday_medium(),
        Weekday::Sunday => text::sunday_medium(),
    }
}

/// Today's songs. Songs cached on another day are not shown while they load.
pub fn songs(cx: &mut Context<Asked<Vec<DailySong>>>) -> Asked<Vec<DailySong>> {
    Asked::since(
        began(),
        HOUR,
        CacheKey::daily_songs,
        |service| service.daily_songs(),
        cx,
    )
}

/// The queue source of the daily songs.
pub fn source() -> Source {
    Source {
        origin: Origin::Daily,
        name: common::daily().into(),
        scene: Scene::Daily,
    }
}

/// The earlier days with daily songs. Requested each time, because the latest one
/// changes every day.
pub fn past_days(cx: &mut Context<Asked<Vec<Date>>>) -> Asked<Vec<Date>> {
    Asked::new(CacheKey::past_days, |service| service.past_days(), cx)
}

/// The daily songs of an earlier day.
pub fn past(day: Date, cx: &mut Context<Asked<Vec<DailySong>>>) -> Asked<Vec<DailySong>> {
    let key = move || CacheKey::past_daily(day);
    Asked::lasting(DAY, key, move |service| service.past_daily(day), cx)
}

/// Whether the service offers the account the daily songs of earlier days.
pub fn offers_past(cx: &App) -> bool {
    let account = services(cx).library.read(cx).user();
    account.is_some_and(Account::is_paid)
}

pub fn past_source(day: Date) -> Source {
    Source {
        origin: Origin::PastDaily(day),
        name: format!("{} · {}", common::past_daily(), date(day)).into(),
        scene: Scene::Elsewhere,
    }
}

/// Today's songs in one style. Requested each time, because the style may have
/// been changed in another client.
pub fn in_style(cx: &mut Context<Asked<StyleDaily>>) -> Asked<StyleDaily> {
    Asked::since(
        began(),
        Duration::ZERO,
        CacheKey::style_daily,
        |service| service.style_daily(),
        cx,
    )
}

pub fn styles(cx: &mut Context<Asked<Vec<StyleGroup>>>) -> Asked<Vec<StyleGroup>> {
    Asked::lasting(
        DAY,
        CacheKey::daily_styles,
        |service| service.daily_styles(),
        cx,
    )
}

/// Named after the style, so that lists in different styles can be told apart.
pub fn style_source(style: Option<&Style>) -> Source {
    let name = match style {
        Some(style) => format!("{} · {}", common::style_daily(), style.name),
        None => common::style_daily().to_owned(),
    };
    Source {
        origin: Origin::StyleDaily,
        name: name.into(),
        scene: Scene::Daily,
    }
}
