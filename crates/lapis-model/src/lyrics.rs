use std::{sync::Arc, time::Duration};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Lyrics {
    /// The service does not have lyrics for this song yet.
    Missing,
    /// The song has no vocals and therefore no lyrics.
    Instrumental,
    Written(LyricSheet),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricSheet {
    pub credits: Arc<[LyricCredit]>,
    /// If false, the lines have no timestamps and cannot follow playback.
    pub timed: bool,
    /// In the order they are sung. No line is empty.
    pub lines: Arc<[LyricLine]>,
}

/// A credit such as the composer. The service lists credits among the lyric
/// lines although they are not sung.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricCredit {
    pub role: Arc<str>,
    pub names: Arc<str>,
}

/// Times are positions in the whole song, even when only an excerpt is played.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricLine {
    pub start: Duration,
    /// Only known if the words are timed. Otherwise a line lasts until the next
    /// one starts, including any instrumental break in between.
    pub end: Option<Duration>,
    pub text: Arc<str>,
    /// Concatenated, they equal `text`. Empty if only the line is timed.
    pub words: Arc<[LyricWord]>,
    /// `None` on every line if the song has no translation. Single lines can
    /// lack one even if the song has a translation.
    pub translation: Option<Arc<str>>,
    /// The pronunciation in Latin letters. Can be `None` in the same cases as
    /// `translation`.
    pub romanization: Option<Arc<str>>,
}

/// A word, syllable or character, including the space after it. It can start
/// before the previous one has ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricWord {
    pub start: Duration,
    pub end: Duration,
    pub text: Arc<str>,
}
