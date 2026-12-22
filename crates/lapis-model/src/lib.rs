//! The vocabulary shared by the network layer, the player and the interface.
//!
//! Nothing here knows about gpui, HTTP or the shape of a server's answer. The
//! network layer turns answers into these types; the interface only ever sees
//! these types, through [`Backend`].
//!
//! Text is `Arc<str>`: records are cloned into views on every frame, and gpui's
//! `SharedString` takes an `Arc<str>` without copying.

mod backend;
mod catalog;
mod error;
mod id;
mod load;
mod playback;
mod user;

pub use backend::{
    Answer, AudioRequest, AudioStream, Backend, LoginCode, LoginStep, MediaRequest, Purpose, Scene,
    SessionEnd,
};
pub use catalog::{
    Access, AlbumRef, ArtistRef, Artwork, Block, Playability, Playlist, PlaylistKind,
    PlaylistSummary, Quality, Song, Tag, TrackEntry,
};
pub use error::{Error, ErrorKind, Result};
pub use id::{AlbumId, ArtistId, PlaylistId, SongId, UserId};
pub use load::{Load, Phase};
pub use playback::{Container, Media, PlayMode, PlayState, Trial};
pub use user::{Account, Membership, UserRef};
