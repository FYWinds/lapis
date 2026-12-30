//! Plays audio files, including files that are still being downloaded.
//!
//! An [`Engine`] is given the current and the next track. It decodes them, joins
//! or crossfades them, normalizes their loudness, applies the equalizer and
//! switches outputs when devices are added or removed. It does not know about
//! songs, queues or the network: a track is a number with a [`ByteSource`].
//!
//! Every track is decoded on its own thread into a ring buffer. The output
//! thread reads the samples from there and never blocks. In addition, every
//! engine has one thread that handles commands and reports events.
//!
//! [`measure`] determines the loudness of a file, which the engine needs for
//! loudness normalization, and [`probe`] determines its format.

mod deck;
mod decode;
mod engine;
mod error;
mod measure;
mod output;
mod programs;
mod render;
mod resample;
mod source;
#[cfg(feature = "testing")]
mod test_time;
mod time;

pub use decode::{Codec, Format};
pub use engine::{
    Crossfade, Engine, Event, Loudness, MAX_CROSSFADE, OutputSettings, Part, Position,
    PreviewEvent, State, Stats, Track, TrackId,
};
pub use error::{Error, Result, Unsupported};
pub use measure::{Measured, Measurement, measure, probe};
pub use output::{Device, DeviceId, Host, MakeRenderer, OutputError, Stream};
pub use programs::{Listener, Program};
pub use render::{
    BAND_FREQUENCIES, BANDS, Curve, Equalizer, MAX_BAND_GAIN, MAX_SPEED, MIN_SPEED, Renderer,
};
pub use source::{ByteSource, FileSource};
#[cfg(feature = "testing")]
pub use test_time::TestTime;

#[cfg(test)]
mod testing;
