//! Records that come back from many endpoints, and what they are turned into.
//!
//! Each file has the record as the service writes it and the conversion to the
//! type of the model. What only one endpoint has belongs next to the code that
//! asks it.

// Goes when the last placeholder does: then something uses all of it.
#![allow(
    dead_code,
    reason = "some of the endpoints that need these are not written yet"
)]

pub mod access;
pub mod albums;
pub mod artists;
pub mod devices;
pub mod json;
pub mod pages;
pub mod pictures;
pub mod playlists;
pub mod podcasts;
pub mod songs;
pub mod users;
