//! Playing music: the queue, and what turns its songs into sound.
//!
//! A [`Player`] goes through a [`queue::Queue`]. For each song it gets the
//! address from the backend, or a file from the cache, and gives the audio
//! engine something to read that loads while it plays. Files of the user's own
//! come from [`LocalFiles`], also for songs of the service unless that has a
//! better one. What comes next is loaded ahead of time, so that
//! one song follows the other without a gap.

mod cache;
mod clock;
mod data;
mod download;
mod fetch;
mod local;
mod player;
pub mod queue;
#[cfg(test)]
mod testing;

pub use cache::{CacheConfig, Listener};
pub use fetch::{Better, Stream};
pub use lapis_audio::{
    ByteSource, Curve, Device, DeviceId, Equalizer, Host, Loudness, OutputError, Part,
};
pub use lapis_disk::Watch;
pub use local::{LocalFile, LocalFiles};
pub use player::{
    Config, Fade, Heard, OnBetter, OnHeard, Paused, Player, Position, Setback, SetbackKind,
    Settings, Snapshot, Timer, Window,
};
