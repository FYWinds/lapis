use std::{sync::Arc, time::Duration};

use serde::{Deserialize, Serialize};

use crate::{Error, Quality, SongId};

/// How the queue goes on. One button goes through them in this order.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PlayMode {
    Sequence,
    #[default]
    LoopAll,
    LoopOne,
    Shuffle,
    /// Recommended songs mixed with liked ones after the current song.
    Heartbeat,
}

impl PlayMode {
    pub const ALL: [Self; 5] = [
        Self::Sequence,
        Self::LoopAll,
        Self::LoopOne,
        Self::Shuffle,
        Self::Heartbeat,
    ];
}

/// Where to get the sound of a song, for a while.
#[derive(Debug, Clone, PartialEq)]
pub struct Media {
    pub song: SongId,
    pub url: Arc<str>,
    /// What the server gave, which may be less than what was asked for.
    pub quality: Quality,
    /// As the server names it. The decoder looks at the bytes instead.
    pub container: Option<Container>,
    /// Bytes.
    pub size: u64,
    /// Bits per second.
    pub bitrate: u32,
    /// Loudness correction in dB; missing when it was not measured.
    pub gain: Option<f32>,
    /// The loudest sample, 1 being full scale. Without it the sound cannot be
    /// made louder safely.
    pub peak: Option<f32>,
    /// Lower-case hex digest of the file; names it in the cache.
    pub md5: Option<Arc<str>>,
    /// When the address stops working, counted from the answer.
    pub valid_for: Duration,
    pub trial: Option<Trial>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Container {
    Mp3,
    M4a,
    Flac,
    Other,
}

/// The file is an excerpt: its first second is `start` in the whole song.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Trial {
    pub start: Duration,
    pub end: Duration,
}

/// What the player is doing with the current song.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum PlayState {
    /// Nothing in the queue.
    #[default]
    Empty,
    /// Asking for the address, or waiting for enough of the file.
    Loading,
    Playing,
    Paused,
    Failed(Error),
}
