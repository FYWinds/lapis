//! Made-up data for building the interface before the network layer exists: a
//! [`Backend`](lapis_model::Backend) that invents a catalogue and can be told
//! to misbehave. Every name in it is invented; none comes from a real service.

mod backend;
mod catalogue;
mod pictures;

pub use backend::FakeBackend;
#[cfg(feature = "devtools")]
pub use backend::Scene;
pub use pictures::load as load_picture;
