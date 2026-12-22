//! Playing music: the queue, and what turns its songs into sound.
//!
//! A [`Player`] goes through a [`queue::Queue`]. For each song it gets the
//! address from the backend, or a file from the cache, and gives the audio
//! engine something to read that loads while it plays. What comes next is
//! loaded ahead of time, so that one song follows the other without a gap.

mod cache;
mod clock;
mod data;
mod download;
mod fetch;
mod player;
pub mod queue;
#[cfg(test)]
mod testing;

pub use cache::CacheConfig;
pub use fetch::Stream;
pub use lapis_audio::{
    BAND_FREQUENCIES, BANDS, Curve, Device, DeviceId, Equalizer, Host, MAX_BAND_GAIN,
    MAX_CROSSFADE, OutputError,
};
pub use player::{Config, Fade, Player, Position, Setback, SetbackKind, Settings, Snapshot, Watch};
