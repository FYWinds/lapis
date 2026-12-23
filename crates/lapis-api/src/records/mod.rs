//! Records that many endpoints return, and what they are converted to.
//!
//! Each file contains the record as the service sends it and the conversion to
//! the type in the model. Records of a single endpoint belong next to the code
//! that requests them.

pub mod access;
pub mod albums;
pub mod artists;
pub mod devices;
pub mod files;
pub mod json;
pub mod pages;
pub mod pictures;
pub mod playlists;
pub mod podcasts;
pub mod songs;
pub mod users;
