//! Made-up data for building the interface without an account and without the
//! network: a [`Backend`](lapis_model::Backend) that invents a catalogue and
//! can be told to misbehave, and an output nobody hears. Every name in it is
//! invented; none comes from a real service.

mod backend;
mod catalogue;
mod connection;
mod devices;
mod downloads;
#[cfg(feature = "devtools")]
mod folders;
mod pictures;
mod playlists;
#[cfg(feature = "devtools")]
mod pretend;
mod session;
mod sound;
mod talk;
mod trials;

pub use backend::{FakeBackend, Scene};
pub use catalogue::picks;
#[cfg(feature = "devtools")]
pub use connection::Signer;
#[cfg(feature = "devtools")]
pub use folders::next_folder;
pub use pictures::load as load_picture;
#[cfg(feature = "devtools")]
pub use pretend::{Releases, offer, offer_made_up, pretend};
#[cfg(feature = "devtools")]
pub use session::{Phone, ways_to_end};
#[cfg(feature = "devtools")]
pub use trials::Way;
