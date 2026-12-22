use std::{sync::Arc, time::Duration};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Lyrics {
    /// Nobody has written them down yet.
    Missing,
    /// There is nothing to write down.
    Instrumental,
    Written(LyricSheet),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricSheet {
    pub credits: Arc<[LyricCredit]>,
    /// Without, the lines have no times: nothing can follow the music.
    pub timed: bool,
    /// In the order they are sung, none of them empty.
    pub lines: Arc<[LyricLine]>,
}

/// Who did what: not sung, though it stands among the lines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricCredit {
    pub role: Arc<str>,
    pub names: Arc<str>,
}

/// Times are positions in the whole song, also when only an excerpt plays.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricLine {
    pub start: Duration,
    /// Known when the words are timed. Otherwise a line lasts until the next
    /// one, however long the music between them.
    pub end: Option<Duration>,
    pub text: Arc<str>,
    /// Put together they are `text`. Empty when only the line is timed.
    pub words: Arc<[LyricWord]>,
    /// Missing on every line of a song that has none, and on single lines of
    /// one that does.
    pub translation: Option<Arc<str>>,
    /// How it is pronounced, in Latin letters. Missing like `translation`.
    pub romanization: Option<Arc<str>>,
}

/// A word, a syllable or a character, with the space after it. It can start
/// before the one ahead of it has ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricWord {
    pub start: Duration,
    pub end: Duration,
    pub text: Arc<str>,
}
