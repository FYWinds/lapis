//! What lapis keeps on this machine between two runs.
//!
//! - [`Preferences`] holds the [`Settings`], in a text file made to be read and
//!   edited by people.
//! - [`Store`] holds everything else, in a [`Database`]. What belongs to an
//!   account is behind a [`Profile`], which only sees its own.
//!
//! Nothing here makes the caller wait for the disk, except for opening the
//! settings: without them the first window would have the wrong looks. Whatever
//! is damaged is put aside and started afresh.
//!
//! Points in time are milliseconds since the epoch.

mod database;
mod preferences;
pub mod settings;
mod store;

pub use database::{Database, Opened, Reply, Schema, Step};
pub use lapis_disk::Watch;
pub use preferences::Preferences;
/// For the [`Schema`]s and the work of other crates: only one version of SQLite
/// can be linked into a program.
pub use rusqlite;
pub use settings::Settings;
pub use store::{
    CacheKey, Cached, Collected, CollectedState, EpisodeProgress, HomeShelf, HomeTile, Layout,
    ListFace, ListProgress, ListSpot, PastSearch, Pin, Profile, SCHEMA, SavedQueue, ShelfPlace,
    SidebarSection, SongPlays, Store, UnfinishedEpisode, Update,
};
