//! Made-up data for building the interface without an account and without the
//! network: a [`Backend`](lapis_model::Backend) that invents a catalogue and
//! can be told to misbehave, and an output nobody hears. Every name in it is
//! invented; none comes from a real service.

mod abroad;
mod albums;
mod backend;
mod catalogue;
mod connection;
mod devices;
mod files;
mod history;
mod home;
mod past;
mod people;
mod pictures;
mod playlists;
mod podcasts;
mod search;
mod session;
mod sound;
mod talk;
mod trials;
mod verses;
mod world;

pub use backend::{FakeBackend, Scene, answer_at_once};
pub use catalogue::picks;
pub use connection::Signer;
pub use devices::Listing;
pub use files::Traffic;
pub use past::past;
pub use pictures::PictureLine;
pub use podcasts::{episode, some_episode};
pub use session::{Phone, ways_to_end};
pub use sound::Silence;
pub use trials::Way;
pub use verses::Verses;
