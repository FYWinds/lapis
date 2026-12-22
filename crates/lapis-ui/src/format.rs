//! Numbers and times in words, the same everywhere.

use std::time::Duration;

use jiff::{Timestamp, civil::Date, tz::TimeZone};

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
            now: Timestamp::now().as_millisecond(),
        }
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
}
