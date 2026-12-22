//! Numbers and times in words, the same everywhere.

use std::sync::LazyLock;
use std::time::Duration;

use gpui::{FontFeatureTag, FontFeatures};
use jiff::civil::{Date, Weekday};
use jiff::{Timestamp, tz::TimeZone};

use crate::text::format as text;

/// Digits of one width, for a number that changes in place.
pub fn tabular() -> FontFeatures {
    static TABULAR: LazyLock<FontFeatures> =
        LazyLock::new(|| FontFeatures::new(FontFeatureTag::new(*b"tnum").map(|tag| (tag, 1))));
    TABULAR.clone()
}

/// `3:05`, or `1:02:03` from an hour on.
pub fn clock(length: Duration) -> String {
    let seconds = length.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// `1 小时 4 分钟`.
pub fn length(length: Duration) -> String {
    let minutes = (length.as_secs() + 30) / 60;
    match (minutes / 60, minutes % 60) {
        (0, minutes) => text::minutes(minutes),
        (hours, minutes) => text::hours_minutes(hours, minutes),
    }
}

/// How often something was played: `9214`, `1.2万`, `345万`, `1.2亿`.
pub fn count(value: u64) -> String {
    let unit = match value {
        0..10_000 => return value.to_string(),
        10_000..100_000_000 => 10_000.,
        _ => 100_000_000.,
    };
    let scaled = value as f64 / unit;
    let digits = if scaled < 100. {
        format!("{scaled:.1}")
    } else {
        format!("{scaled:.0}")
    };
    // One digit after the point, and none that says nothing.
    let digits = digits.strip_suffix(".0").unwrap_or(&digits);
    if value < 100_000_000 {
        text::ten_thousands(digits)
    } else {
        text::hundred_millions(digits)
    }
}

/// How large a file is: `812 KB`, `8.4 MB`, `1.2 GB`.
pub fn size(bytes: u64) -> String {
    const KB: f64 = 1024.;
    let bytes = bytes as f64;
    if bytes < KB * KB {
        text::kilobytes(format_args!("{:.0}", bytes / KB))
    } else if bytes < KB * KB * KB {
        text::megabytes(format_args!("{:.1}", bytes / KB / KB))
    } else {
        text::gigabytes(format_args!("{:.1}", bytes / KB / KB / KB))
    }
}

/// `10,240`.
pub fn thousands(value: usize) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// Turns points in time into days where the user is. Keep one for a whole
/// list: looking the time zone up is the expensive part.
pub struct Calendar {
    zone: TimeZone,
    now: i64,
}

impl Calendar {
    /// Times are milliseconds since the epoch.
    pub fn now() -> Self {
        Self {
            zone: TimeZone::system(),
            now: crate::clock::now().as_millisecond(),
        }
    }

    /// The same more loosely, for what people say: `刚刚`, `5 分钟前`,
    /// `今天 14:05`, `昨天 23:10`, `3月5日`, `2024年3月5日`.
    pub fn moment(&self, at: i64) -> String {
        let minutes = (self.now - at) / 60_000;
        match minutes {
            ..1 => return text::just_now().to_owned(),
            1..60 => return text::minutes_ago(minutes),
            _ => {}
        }
        let (day, today) = (self.day(at), self.day(self.now));
        if day == today {
            text::today_at(self.time(at))
        } else if day.tomorrow().is_ok_and(|next| next == today) {
            text::yesterday_at(self.time(at))
        } else if day.year() == today.year() {
            text::short_day(day.month(), day.day())
        } else {
            text::short_day_and_year(day.year(), day.month(), day.day())
        }
    }

    /// For what stands under a heading that says the day: `12 分钟前`, `21:08`,
    /// `周六 22:10`, `11 月 3 日`, `2024 年 11 月 3 日`.
    pub fn within_day(&self, at: i64) -> String {
        let day = self.day(at);
        match self.days_since(at) {
            ..=0 => self.ago(at),
            1 => self.time(at),
            2..7 => {
                let time = self.time(at);
                match day.weekday() {
                    Weekday::Monday => text::monday_at(time),
                    Weekday::Tuesday => text::tuesday_at(time),
                    Weekday::Wednesday => text::wednesday_at(time),
                    Weekday::Thursday => text::thursday_at(time),
                    Weekday::Friday => text::friday_at(time),
                    Weekday::Saturday => text::saturday_at(time),
                    Weekday::Sunday => text::sunday_at(time),
                }
            }
            _ if day.year() == self.day(self.now).year() => text::day(day.month(), day.day()),
            _ => self.day_in_words(at),
        }
    }

    /// `2026 年 12 月 21 日`.
    pub fn day_in_words(&self, at: i64) -> String {
        let day = self.day(at);
        text::day_and_year(day.year(), day.month(), day.day())
    }

    /// How many midnights ago something was.
    pub fn days_since(&self, at: i64) -> i32 {
        let days = self.day(self.now) - self.day(at);
        days.get_days()
    }

    /// The day alone, for what comes out once a day or less: `今天`, `昨天`,
    /// `11 月 3 日`, `2024 年 11 月 3 日`.
    pub fn on_day(&self, at: i64) -> String {
        let day = self.day(at);
        match self.days_since(at) {
            ..=0 => text::today().to_owned(),
            1 => text::yesterday().to_owned(),
            _ if day.year() == self.day(self.now).year() => text::day(day.month(), day.day()),
            _ => text::day_and_year(day.year(), day.month(), day.day()),
        }
    }

    fn time(&self, at: i64) -> String {
        let at = Timestamp::from_millisecond(at).unwrap_or_default();
        let time = at.to_zoned_datetime(self.zone.clone()).time();
        format!("{:02}:{:02}", time.hour(), time.minute())
    }

    /// The day of a point in time; the epoch for one out of range.
    pub fn day(&self, at: i64) -> Date {
        Timestamp::from_millisecond(at)
            .unwrap_or_default()
            .to_zoned_datetime(self.zone.clone())
            .date()
    }

    /// `2026-12-21`.
    pub fn date(&self, at: i64) -> String {
        let day = self.day(at);
        format!("{}-{:02}-{:02}", day.year(), day.month(), day.day())
    }

    /// `刚刚`, `4 小时前`, `昨天`, `12 天前`, then the date.
    pub fn ago(&self, at: i64) -> String {
        let minutes = (self.now - at) / 60_000;
        match minutes {
            ..1 => text::just_now().to_owned(),
            1..60 => text::minutes_ago(minutes),
            60..1440 => text::hours_ago(minutes / 60),
            1440..2880 => text::yesterday().to_owned(),
            2880..43_200 => text::days_ago(minutes / 1440),
            _ => self.date(at),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_lose_digits_only_where_they_say_nothing() {
        let cases = [
            (0, "0".to_owned()),
            (9_999, "9999".to_owned()),
            (10_000, text::ten_thousands("1")),
            (12_345, text::ten_thousands("1.2")),
            (3_450_000, text::ten_thousands("345")),
            (120_000_000, text::hundred_millions("1.2")),
        ];
        for (value, said) in cases {
            assert_eq!(count(value), said);
        }
    }

    #[test]
    fn thousands_are_grouped_from_the_right() {
        for (value, text) in [
            (0, "0"),
            (999, "999"),
            (1_000, "1,000"),
            (1_234_567, "1,234,567"),
        ] {
            assert_eq!(thousands(value), text);
        }
    }

    #[test]
    fn times_carry_into_the_next_unit() {
        assert_eq!(clock(Duration::from_secs(59)), "0:59");
        assert_eq!(clock(Duration::from_secs(3723)), "1:02:03");
        // 59 minutes and 40 seconds round up to a full hour.
        assert_eq!(length(Duration::from_secs(3580)), text::hours_minutes(1, 0));
    }

    #[test]
    fn the_past_is_told_in_the_largest_unit_that_fits() {
        const MINUTE: i64 = 60_000;
        let calendar = Calendar {
            zone: TimeZone::UTC,
            now: 1_798_000_000_000,
        };
        let ago = |minutes: i64| calendar.ago(calendar.now - minutes * MINUTE);
        assert_eq!(ago(-5), text::just_now());
        assert_eq!(ago(59), text::minutes_ago(59));
        assert_eq!(ago(1439), text::hours_ago(23));
        assert_eq!(ago(1440), text::yesterday());
        assert_eq!(ago(2880), text::days_ago(2));
        assert_eq!(ago(43_200), "2026-11-23");
    }

    #[test]
    fn under_a_day_only_the_rest_of_it_is_told() {
        const HOUR: i64 = 3_600_000;
        // Wednesday, the 23rd of December 2026, 04:26 in UTC.
        let calendar = Calendar {
            zone: TimeZone::UTC,
            now: 1_798_000_000_000,
        };
        let told = |hours: i64| calendar.within_day(calendar.now - hours * HOUR);
        assert_eq!(told(4), text::hours_ago(4));
        assert_eq!(told(5), "23:26");
        assert_eq!(told(29), text::monday_at("23:26"));
        assert_eq!(told(24 * 7), text::day(12, 16));
        assert_eq!(told(24 * 365), text::day_and_year(2025, 12, 23));
    }
}
