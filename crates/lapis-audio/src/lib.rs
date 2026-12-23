//! Plays audio files that may still be loading.
//!
//! An [`Engine`] is told what to play now and what comes next; it decodes,
//! joins or crossfades the tracks, evens out their loudness, applies the
//! equalizer and follows the output devices as they come and go. It knows
//! nothing about songs, queues or the network: tracks are numbers with a
//! [`ByteSource`].
//!
//! Every track is decoded on a thread of its own into a ring buffer. The output
//! thread takes the samples from there and never waits for anything. A third
//! kind of thread, one per engine, takes the orders and tells about events.
//!
//! [`measure`] finds out how loud a file is, for the engine to go by later, and
//! [`probe`] what it is.

mod deck;
mod decode;
mod engine;
mod error;
mod measure;
mod output;
mod render;
mod resample;
mod source;
mod time;

pub use decode::{Codec, Format};
pub use engine::{
    Crossfade, Engine, Event, Loudness, MAX_CROSSFADE, Part, Position, State, Stats, Track, TrackId,
};
pub use error::{Error, Result, Unsupported};
pub use measure::{Measured, Measurement, measure, probe};
pub use output::{Device, DeviceId, Host, MakeRenderer, OutputError, Stream};
pub use render::{
    BAND_FREQUENCIES, BANDS, Curve, Equalizer, MAX_BAND_GAIN, MAX_SPEED, MIN_SPEED, Renderer,
};
pub use source::{ByteSource, FileSource};

#[cfg(test)]
mod testing;
