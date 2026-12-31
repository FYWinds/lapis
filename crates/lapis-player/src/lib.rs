//! The playback queue, and the player that turns it into sound.
//!
//! A [`Player`] works through a [`queue::Queue`]. For each song it requests the
//! address from the backend, or opens a file from the cache, and gives the audio
//! engine a source that can be read while it is still loading. Local files come
//! from [`LocalFiles`]. They are also used for songs of the service, unless the
//! service offers a better quality. The next track is loaded ahead of time for
//! gapless playback.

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
    ByteSource, Curve, Device, DeviceId, Equalizer, Host, Loudness, OutputError, OutputSettings,
    Part, Program,
};
pub use lapis_disk::Watch;
pub use local::{LocalFile, LocalFiles};
pub use player::{
    Config, Fade, Heard, OnBetter, OnDevice, OnHeard, OnReplaced, OtherSound, Paused, Player,
    Position, Preview, PreviewStart, PreviewState, Replaced, ReplacedBy, Setback, SetbackKind,
    Settings, Snapshot, Timer, Window,
};
