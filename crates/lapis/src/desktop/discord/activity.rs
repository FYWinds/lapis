//! The activity sent to Discord for the current track.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use crate::text::desktop as text;

/// Activity type "Listening to".
const LISTENING: u8 = 2;
/// Shows the title after "Listening to" in the member list.
const SHOWS_TITLE: u8 = 2;
/// Limits for the length of a text, in UTF-16 code units. Discord rejects the
/// whole activity if one text is shorter or longer.
const SHORTEST: usize = 2;
const LONGEST: usize = 128;
/// Maximum length of a cover URL.
const LONGEST_COVER: usize = 300;
/// An invisible character. Discord trims spaces.
const FILLER: char = '\u{3164}';
/// How far the position may differ from the one Discord shows, in milliseconds.
const SLACK: i64 = 2_000;

/// The details that stay the same while a track is playing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct About {
    pub title: Arc<str>,
    /// The artists or the podcast.
    pub by: Arc<str>,
    /// The album; empty without one.
    pub from: Arc<str>,
    /// Public URLs.
    pub cover: Option<String>,
    pub page: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Activity {
    about: About,
    /// Start time as if the track had played without a pause, in Unix
    /// milliseconds.
    began: i64,
    ends: Option<i64>,
}

impl Activity {
    /// `at` and `length` are measured at normal speed.
    pub fn new(
        about: About,
        at: Duration,
        length: Option<Duration>,
        speed: f32,
        now: jiff::Timestamp,
    ) -> Self {
        let takes = |time: Duration| (time.as_secs_f64() * 1_000. / f64::from(speed)) as i64;
        let began = now.as_millisecond() - takes(at);
        Self {
            about,
            began,
            ends: length.map(|length| began + takes(length)),
        }
    }

    /// Whether Discord needs no update if it already shows `other`.
    pub fn is_still(&self, other: &Self) -> bool {
        let is_near = |one: i64, other: i64| (one - other).abs() <= SLACK;
        let ends = match (self.ends, other.ends) {
            (Some(one), Some(other)) => is_near(one, other),
            (one, other) => one == other,
        };
        ends && is_near(self.began, other.began) && self.about == other.about
    }

    pub fn to_json(&self) -> Value {
        let About {
            title,
            by,
            from,
            cover,
            page,
        } = &self.about;
        let mut activity = json!({
            "type": LISTENING,
            "status_display_type": SHOWS_TITLE,
            "timestamps": { "start": self.began },
            "assets": {},
        });
        if let Some(ends) = self.ends {
            activity["timestamps"]["end"] = ends.into();
        }
        if let Some(title) = fitting(title) {
            activity["details"] = title.into();
        }
        if let Some(by) = fitting(by) {
            activity["state"] = by.into();
        }
        if let Some(from) = fitting(from) {
            activity["assets"]["large_text"] = from.into();
        }
        if let Some(cover) = cover.as_ref().filter(|it| it.len() <= LONGEST_COVER) {
            activity["assets"]["large_image"] = cover.as_str().into();
        }
        if let Some(page) = page {
            activity["details_url"] = page.as_str().into();
            activity["buttons"] = json!([{ "label": text::discord_open(), "url": page }]);
        }
        activity
    }
}

/// Fits a text to Discord's length limits. Returns `None` for blank texts.
fn fitting(text: &str) -> Option<String> {
    let text = text.trim();
    let length = text.encode_utf16().count();
    if length == 0 {
        return None;
    }
    if length <= LONGEST {
        let missing = SHORTEST.saturating_sub(length);
        let filler = std::iter::repeat_n(FILLER, missing);
        return Some(text.chars().chain(filler).collect());
    }
    let mut room = LONGEST - 1;
    let mut cut: String = text
        .chars()
        .take_while(|letter| {
            let left = room.checked_sub(letter.len_utf16());
            room = left.unwrap_or(0);
            left.is_some()
        })
        .collect();
    cut.push('…');
    Some(cut)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_have_a_length_that_is_taken() {
        let length = |text: &str| fitting(text).unwrap().encode_utf16().count();
        assert_eq!(length("我"), 2);
        assert_eq!(fitting(&"我".repeat(129)).unwrap(), "我".repeat(127) + "…");
        // An emoji is two units long and must not be cut in half.
        assert_eq!(length(&"🎵".repeat(80)), 127);
    }
}
