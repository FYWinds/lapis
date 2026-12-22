//! Numbers and times in words, the same everywhere.

use std::sync::LazyLock;
use std::time::Duration;

use gpui::{FontFeatureTag, FontFeatures};
use jiff::{Timestamp, civil::Date, tz::TimeZone};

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
        (0, minutes) => format!("{minutes} 分钟"),
        (hours, minutes) => format!("{hours} 小时 {minutes} 分钟"),
    }
}

/// How often something was played: `9214`, `1.2万`, `345万`, `1.2亿`.
pub fn count(value: u64) -> String {
    let (unit, name) = match value {
        0..10_000 => return value.to_string(),
        10_000..100_000_000 => (10_000., "万"),
        _ => (100_000_000., "亿"),
    };
    let scaled = value as f64 / unit;
    if scaled < 100. {
        // One digit after the point, and none that says nothing.
        let text = format!("{scaled:.1}");
        format!("{}{name}", text.strip_suffix(".0").unwrap_or(&text))
    } else {
        format!("{scaled:.0}{name}")
    }
}

/// How large a file is: `812 KB`, `8.4 MB`, `1.2 GB`.
pub fn size(bytes: u64) -> String {
    const KB: f64 = 1024.;
    let bytes = bytes as f64;
    if bytes < KB * KB {
        format!("{:.0} KB", bytes / KB)
    } else if bytes < KB * KB * KB {
        format!("{:.1} MB", bytes / KB / KB)
    } else {
        format!("{:.1} GB", bytes / KB / KB / KB)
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

/// How far a development build pretends the clock has run on, in milliseconds.
#[cfg(feature = "devtools")]
pub static AHEAD: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

/// Now, in milliseconds since the epoch.
fn now() -> i64 {
    let now = Timestamp::now().as_millisecond();
    #[cfg(feature = "devtools")]
    let now = now + AHEAD.load(std::sync::atomic::Ordering::Relaxed);
    now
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
            now: now(),
        }
    }

    /// The same more loosely, for what people say: `刚刚`, `5 分钟前`,
    /// `今天 14:05`, `昨天 23:10`, `3月5日`, `2024年3月5日`.
    pub fn moment(&self, at: i64) -> String {
        let minutes = (self.now - at) / 60_000;
        match minutes {
            ..1 => return "刚刚".to_owned(),
            1..60 => return format!("{minutes} 分钟前"),
            _ => {}
        }
        let (day, today) = (self.day(at), self.day(self.now));
        if day == today {
            format!("今天 {}", self.time(at))
        } else if day.tomorrow().is_ok_and(|next| next == today) {
            format!("昨天 {}", self.time(at))
        } else if day.year() == today.year() {
            format!("{}月{}日", day.month() as u32, day.day())
        } else {
            format!("{}年{}月{}日", day.year(), day.month() as u32, day.day())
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
                const NAMES: [&str; 7] = ["一", "二", "三", "四", "五", "六", "日"];
                let name = NAMES[day.weekday().to_monday_zero_offset() as usize];
                format!("周{name} {}", self.time(at))
            }
            _ if day.year() == self.day(self.now).year() => {
                format!("{} 月 {} 日", day.month(), day.day())
            }
            _ => self.day_in_words(at),
        }
    }

    /// `2026 年 12 月 21 日`.
    pub fn day_in_words(&self, at: i64) -> String {
        let day = self.day(at);
        format!("{} 年 {} 月 {} 日", day.year(), day.month(), day.day())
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
            ..=0 => "今天".to_owned(),
            1 => "昨天".to_owned(),
            _ if day.year() == self.day(self.now).year() => {
                format!("{} 月 {} 日", day.month(), day.day())
            }
            _ => format!("{} 年 {} 月 {} 日", day.year(), day.month(), day.day()),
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
            ..1 => "刚刚".to_owned(),
            1..60 => format!("{minutes} 分钟前"),
            60..1440 => format!("{} 小时前", minutes / 60),
            1440..2880 => "昨天".to_owned(),
            2880..43_200 => format!("{} 天前", minutes / 1440),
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
            (0, "0"),
            (9_999, "9999"),
            (10_000, "1万"),
            (12_345, "1.2万"),
            (3_450_000, "345万"),
            (120_000_000, "1.2亿"),
        ];
        for (value, text) in cases {
            assert_eq!(count(value), text);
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
        assert_eq!(length(Duration::from_secs(3580)), "1 小时 0 分钟");
    }

    #[test]
    fn the_past_is_told_in_the_largest_unit_that_fits() {
        const MINUTE: i64 = 60_000;
        let calendar = Calendar {
            zone: TimeZone::UTC,
            now: 1_798_000_000_000,
        };
        let ago = |minutes: i64| calendar.ago(calendar.now - minutes * MINUTE);
        assert_eq!(ago(-5), "刚刚");
        assert_eq!(ago(59), "59 分钟前");
        assert_eq!(ago(1439), "23 小时前");
        assert_eq!(ago(1440), "昨天");
        assert_eq!(ago(2880), "2 天前");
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
        assert_eq!(told(4), "4 小时前");
        assert_eq!(told(5), "23:26");
        assert_eq!(told(29), "周一 23:26");
        assert_eq!(told(24 * 7), "12 月 16 日");
        assert_eq!(told(24 * 365), "2025 年 12 月 23 日");
    }
}
