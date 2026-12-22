//! Made-up data for building the interface without an account and without the
//! network: a [`Backend`](lapis_model::Backend) that invents a catalogue and
//! can be told to misbehave, and an output nobody hears. Every name in it is
//! invented; none comes from a real service.

mod albums;
mod backend;
mod catalogue;
mod connection;
mod devices;
mod files;
mod history;
mod home;
#[cfg(feature = "devtools")]
mod past;
mod people;
mod pictures;
mod playlists;
mod podcasts;
#[cfg(feature = "devtools")]
mod pretend;
mod search;
mod session;
mod sound;
mod talk;
mod trials;
mod verses;
mod world;

pub use backend::{FakeBackend, Scene};
pub use catalogue::picks;
#[cfg(feature = "devtools")]
pub use connection::Signer;
#[cfg(feature = "devtools")]
pub use files::Traffic;
#[cfg(feature = "devtools")]
pub use past::{past, set_past};
#[cfg(feature = "devtools")]
pub use pictures::PictureLine;
#[cfg(feature = "devtools")]
pub use podcasts::episode;
#[cfg(feature = "devtools")]
pub use pretend::{Releases, offer, offer_made_up, pretend};
#[cfg(feature = "devtools")]
pub use session::{Phone, ways_to_end};
#[cfg(feature = "devtools")]
pub use sound::Silence;
#[cfg(feature = "devtools")]
pub use trials::Way;
#[cfg(feature = "devtools")]
pub use verses::Verses;
