//! Local data that lapis keeps between two runs.
//!
//! - [`Preferences`] holds the [`Settings`] in a text file that users can read
//!   and edit.
//! - [`Store`] holds everything else in a [`Database`]. Data that belongs to an
//!   account is accessed through a [`Profile`], which only sees that account.
//!
//! Nothing here blocks the caller on disk access, except for opening the
//! settings: without them, the first window would have the wrong appearance.
//! Damaged files are set aside and replaced with new ones.
//!
//! Timestamps are in milliseconds since the Unix epoch.

mod database;
mod preferences;
pub mod settings;
mod store;

pub use database::{Database, Opened, Reply, Schema, Step};
pub use lapis_disk::Watch;
pub use preferences::Preferences;
/// For the [`Schema`]s and jobs of other crates, because a program can only link
/// one version of SQLite.
pub use rusqlite;
pub use settings::Settings;
pub use store::{
    Asker, Availability, CacheKey, Cached, Collected, CollectedState, EpisodeProgress, HomeShelf,
    HomeTile, Layout, ListFace, ListProgress, ListSpot, PastQueue, PastSearch, Pin, Profile,
    QueueSummary, SCHEMA, SavedQueue, ShelfPlace, SidebarSection, SongChange, SongPlays, Store,
    UnfinishedEpisode, Update, Verdict,
};
