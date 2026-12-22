//! Made-up data for building the interface without an account and without the
//! network: a [`Backend`](lapis_model::Backend) that invents a catalogue and
//! can be told to misbehave, and an output nobody hears. Every name in it is
//! invented; none comes from a real service.

mod backend;
mod catalogue;
mod connection;
mod pictures;
mod playlists;
mod session;
mod sound;
mod talk;
mod trials;

pub use backend::{FakeBackend, Scene};
pub use catalogue::picks;
#[cfg(feature = "devtools")]
pub use connection::Signer;
pub use pictures::load as load_picture;
#[cfg(feature = "devtools")]
pub use session::{Phone, ways_to_end};
pub use sound::Silence;
#[cfg(feature = "devtools")]
pub use trials::Way;
