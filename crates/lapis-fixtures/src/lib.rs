//! Made-up data for developing the interface without an account or a network: a
//! [`Backend`](lapis_model::Backend) with an invented catalog that can also
//! simulate failures, and a silent audio output. All names are invented; none
//! come from a real service.

mod abroad;
mod albums;
mod backend;
mod catalogue;
mod connection;
mod daily;
mod devices;
mod files;
mod history;
mod home;
mod messages;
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
mod wiki;
mod world;

pub use backend::{FakeBackend, Fate, Scene, answer_at_once};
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
