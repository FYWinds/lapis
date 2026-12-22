//! What day it is for things that are new every day, and what part of it.

use gpui::Context;
use jiff::{
    Timestamp, ToSpan as _, ZonedDateTime,
    civil::{Date, Weekday},
    tz::TimeZone,
};
use lapis_model::{DailySong, Origin, Scene};
use lapis_player::queue::Source;
use lapis_store::CacheKey;
use lapis_ui::clock;

use crate::data::asked::{Asked, HOUR};
use crate::text::{common, data as text};

/// The songs of a day come at this hour.
const MORNING: i8 = 6;

/// From Monday on, where there is little room.
pub const WEEKDAYS: [fn() -> &'static str; 7] = [
    text::monday_short,
    text::tuesday_short,
    text::wednesday_short,
    text::thursday_short,
    text::friday_short,
    text::saturday_short,
    text::sunday_short,
];

/// This moment as it is written down, in milliseconds since the epoch.
pub fn stamp() -> i64 {
    Timestamp::now().as_millisecond()
}

pub fn now() -> ZonedDateTime {
    clock::now().to_zoned_datetime(TimeZone::system())
}

/// The day whose songs these are: before the morning still the last one.
pub fn day() -> Date {
    let hours = i64::from(MORNING).hours();
    now()
        .checked_sub(hours)
        .map_or_else(|_| now().date(), |then| then.date())
}

/// When that began, in milliseconds since the epoch.
fn began() -> i64 {
    let morning = day()
        .at(MORNING, 0, 0, 0)
        .to_zoned_datetime(now().time_zone().clone());
    morning.map_or(i64::MIN, |then| then.timestamp().as_millisecond())
}

/// When each of the last days began, today last, and when tomorrow does.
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

/// The day something was at, given in milliseconds since the epoch.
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

/// Today's songs. Those of another day are not shown while they load.
pub fn songs(cx: &mut Context<Asked<Vec<DailySong>>>) -> Asked<Vec<DailySong>> {
    Asked::since(
        began(),
        HOUR,
        CacheKey::daily_songs,
        |service| service.daily_songs(),
        cx,
    )
}

/// What the player is told they are from.
pub fn source() -> Source {
    Source {
        origin: Origin::Daily,
        name: common::daily().into(),
        scene: Scene::Daily,
    }
}
