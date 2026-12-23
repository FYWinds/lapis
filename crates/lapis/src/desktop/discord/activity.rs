//! What Discord is told about what plays.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use crate::text::desktop as text;

/// "Listening to".
const LISTENING: u8 = 2;
/// In the list of members, the title stands after that.
const SHOWS_TITLE: u8 = 2;
/// Of a text, in the units of UTF-16. Discord refuses everything if one of them
/// is shorter or longer.
const SHORTEST: usize = 2;
const LONGEST: usize = 128;
/// Of the address of a picture.
const LONGEST_COVER: usize = 300;
/// Looks like nothing. Spaces are cut off by Discord.
const FILLER: char = '\u{3164}';
/// By how many milliseconds a track may be elsewhere than Discord believes.
const SLACK: i64 = 2_000;

/// What does not change while a track plays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct About {
    pub title: Arc<str>,
    /// The artists, or the podcast.
    pub by: Arc<str>,
    /// The album; empty without one.
    pub from: Arc<str>,
    /// Addresses that everybody can open.
    pub cover: Option<String>,
    pub page: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Activity {
    about: About,
    /// In milliseconds of Unix time, as if it had played without a pause.
    began: i64,
    ends: Option<i64>,
}

impl Activity {
    /// `at` and `length` are what they are at the usual speed.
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

    /// Whether Discord shows the right thing with the other one.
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

/// A text as Discord takes it. `None` if there is nothing in it.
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

    fn about() -> About {
        About {
            title: "Lanterns".into(),
            by: "Mira / Ode".into(),
            from: "By the Shore".into(),
            cover: Some("https://p1.music.126.net/a.jpg?param=400y400".into()),
            page: Some("https://music.163.com/song?id=7".into()),
        }
    }

    fn playing(about: About, at: u64, speed: f32) -> Activity {
        let now = jiff::Timestamp::from_millisecond(1_000_000).unwrap();
        let length = Some(Duration::from_secs(200));
        Activity::new(about, Duration::from_secs(at), length, speed, now)
    }

    #[test]
    fn a_song_is_told_with_its_cover_and_its_page() {
        let expected = json!({
            "type": 2,
            "status_display_type": 2,
            "details": "Lanterns",
            "details_url": "https://music.163.com/song?id=7",
            "state": "Mira / Ode",
            "timestamps": { "start": 970_000, "end": 1_170_000 },
            "assets": {
                "large_image": "https://p1.music.126.net/a.jpg?param=400y400",
                "large_text": "By the Shore",
            },
            "buttons": [{
                "label": text::discord_open(),
                "url": "https://music.163.com/song?id=7",
            }],
        });
        assert_eq!(playing(about(), 30, 1.).to_json(), expected);
        assert!(text::discord_open().encode_utf16().count() <= 32);
    }

    #[test]
    fn what_is_not_known_is_left_out() {
        let bare = About {
            by: "".into(),
            from: " ".into(),
            cover: Some(format!("https://a/{}", "b".repeat(300))),
            page: None,
            ..about()
        };
        let now = jiff::Timestamp::from_millisecond(5_000).unwrap();
        let expected = json!({
            "type": 2,
            "status_display_type": 2,
            "details": "Lanterns",
            "timestamps": { "start": 5_000 },
            "assets": {},
        });
        let activity = Activity::new(bare, Duration::ZERO, None, 1., now);
        assert_eq!(activity.to_json(), expected);
    }

    #[test]
    fn a_faster_episode_is_over_sooner() {
        let times = playing(about(), 30, 2.).to_json()["timestamps"].take();
        assert_eq!(times, json!({ "start": 985_000, "end": 1_085_000 }));
    }

    #[test]
    fn only_a_jump_is_worth_telling() {
        let activity = playing(about(), 30, 1.);
        assert!(playing(about(), 31, 1.).is_still(&activity));
        assert!(!playing(about(), 40, 1.).is_still(&activity));
        let other = About {
            title: "Another".into(),
            ..about()
        };
        assert!(!playing(other, 30, 1.).is_still(&activity));
    }

    #[test]
    fn texts_have_a_length_that_is_taken() {
        let length = |text: &str| fitting(text).unwrap().encode_utf16().count();
        assert_eq!(length("我"), 2);
        assert_eq!(fitting("🎵").unwrap(), "🎵");
        assert_eq!(fitting(&"我".repeat(128)).unwrap(), "我".repeat(128));
        assert_eq!(fitting(&"我".repeat(129)).unwrap(), "我".repeat(127) + "…");
        // Half of one of these would be none.
        assert_eq!(length(&"🎵".repeat(80)), 127);
    }
}
