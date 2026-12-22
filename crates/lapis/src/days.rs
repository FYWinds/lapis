//! What day it is for things that are new every day, and what part of it.

use gpui::Context;
use jiff::{ToSpan as _, ZonedDateTime, civil::Date};
use lapis_model::{DailySong, Origin, Scene};
use lapis_player::queue::Source;
use lapis_store::CacheKey;

use crate::asked::Asked;

/// The songs of a day come at this hour.
const MORNING: i8 = 6;

pub const WEEKDAYS: [&str; 7] = ["一", "二", "三", "四", "五", "六", "日"];

/// Now, or what a development build pretends it is.
pub fn now() -> ZonedDateTime {
    let now = ZonedDateTime::now();
    #[cfg(feature = "devtools")]
    if let Ok(hour) = i8::try_from(HOUR.load(std::sync::atomic::Ordering::Relaxed)) {
        let then = now.with().hour(hour).minute(40).build();
        return then.unwrap_or(now);
    }
    now
}

/// What a development build takes for the hour, if it is one.
#[cfg(feature = "devtools")]
pub static HOUR: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(i32::MAX);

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
    format!("{} 月 {} 日", day.month(), day.day())
}

/// `星期二`.
pub fn weekday(day: Date) -> String {
    let name = WEEKDAYS[day.weekday().to_monday_zero_offset() as usize];
    format!("星期{name}")
}

/// Today's songs. Those of another day are not shown while they load.
pub fn songs(cx: &mut Context<Asked<Vec<DailySong>>>) -> Asked<Vec<DailySong>> {
    Asked::since(
        began(),
        CacheKey::daily_songs,
        |service| service.daily_songs(),
        cx,
    )
}

/// What the player is told they are from.
pub fn source() -> Source {
    Source {
        origin: Origin::Daily,
        name: "每日推荐".into(),
        scene: Scene::Daily,
    }
}
