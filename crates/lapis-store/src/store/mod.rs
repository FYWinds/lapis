//! History, playback positions, the seen state of the collection, the availability
//! of songs, and the cache.

mod additions;
mod availability;
mod cache;
mod layout;
mod listening;
mod past_queues;
mod progress;
mod queue;
mod reviews;
mod searches;
mod seen;
#[cfg(test)]
mod tests;

use std::{
    path::Path,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use lapis_model::UserId;
use rusqlite::Connection;

pub use availability::{Asker, Availability, SongChange};
pub use cache::{CacheKey, Cached};
pub use layout::{HomeShelf, HomeTile, Layout, Pin, ShelfPlace, SidebarSection};
pub use listening::SongPlays;
pub use past_queues::{PastQueue, QueueSummary};
pub use progress::{EpisodeProgress, ListFace, ListProgress, ListSpot, UnfinishedEpisode};
pub use queue::SavedQueue;
pub use reviews::Verdict;
pub use searches::PastSearch;
pub use seen::{Collected, CollectedState, Update};

use crate::{Database, Reply, Schema};

/// The tables of [`Store`].
pub const SCHEMA: Schema = Schema {
    name: "store",
    steps: &[
        |file| file.execute_batch(include_str!("schema.sql")),
        |file| {
            file.execute_batch("ALTER TABLE lists ADD COLUMN shuffled INTEGER NOT NULL DEFAULT 0")
        },
        // The ID of a file that is not a song of the service.
        |file| file.execute_batch("ALTER TABLE plays ADD COLUMN file INTEGER"),
        |file| file.execute_batch(include_str!("availability.sql")),
        |file| file.execute_batch(include_str!("past_queues.sql")),
        |file| file.execute_batch(include_str!("reviews.sql")),
        |file| {
            file.execute_batch(
                "-- When the user last added songs to a playlist.
                 CREATE TABLE additions (
                     owner INTEGER NOT NULL,
                     playlist INTEGER NOT NULL,
                     at INTEGER NOT NULL,
                     PRIMARY KEY (owner, playlist)
                 ) WITHOUT ROWID;",
            )
        },
    ],
};

/// Content that can be loaded from the service again has its own file. It makes up
/// most of the writes, and nothing is lost if that file is damaged.
const CACHE: Schema = Schema {
    name: "cache",
    steps: &[
        |file| file.execute_batch(include_str!("cache.sql")),
        // Old entries have a zero for albums and artists without an ID.
        |file| file.execute_batch(r#"DELETE FROM cache WHERE instr(data, '{"id":0,"name":')"#),
    ],
};

/// Milliseconds since the Unix epoch.
type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

/// Clones share the same data.
#[derive(Clone)]
pub struct Store {
    database: Database,
    cache: Database,
    clock: Clock,
    /// In bytes.
    cache_limit: u64,
}

impl Store {
    /// Uses a database that can be shared with other parts of the program. It has
    /// to be opened with [`SCHEMA`]. The cache is always `cache.db` in `dir`.
    pub fn new(database: Database, dir: impl AsRef<Path>) -> Self {
        Self {
            database,
            cache: Database::open_cache(dir.as_ref().join("cache.db"), CACHE),
            clock: Arc::new(now),
            cache_limit: 256 << 20,
        }
    }

    #[cfg(test)]
    fn with_clock(self, clock: Clock) -> Self {
        Self { clock, ..self }
    }

    pub fn database(&self) -> &Database {
        &self.database
    }

    /// Completes when the store and all its profiles have been dropped and the
    /// files are closed. Does not keep them open itself.
    pub fn closed(&self) -> impl Future<Output = ()> + Send + use<> {
        let files = [&self.database, &self.cache].map(|file| file.replaced(u64::MAX));
        async {
            for file in files {
                file.await;
            }
        }
    }

    /// Returns the data of an account, or the data that is used while nobody is
    /// signed in. After the account changes, request another profile.
    pub fn profile(&self, account: Option<UserId>) -> Profile {
        Profile {
            store: self.clone(),
            owner: account.map_or(0, |id| id.0 as i64),
        }
    }

    /// Returns the size of the cached content of all accounts, in bytes.
    pub fn cache_size(&self) -> Reply<u64> {
        self.cache.run(|file| cache::size(file))
    }

    /// Clears the cache of all accounts. Everything in it can be loaded again.
    pub fn clear_cache(&self) -> Reply<()> {
        self.cache.run(|file| {
            file.execute("DELETE FROM cache", [])?;
            shrink(file)
        })
    }
}

/// The data of one account. It has no access to the data of other accounts. Clones
/// share the same data.
///
/// Changes are made in the order they are requested, even if the reply is
/// dropped.
#[derive(Clone)]
pub struct Profile {
    store: Store,
    owner: i64,
}

impl Profile {
    /// Returns the account, or `None` if nobody is signed in.
    pub fn user(&self) -> Option<UserId> {
        (self.owner != 0).then_some(UserId(self.owner as u64))
    }

    fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Connection, i64) -> rusqlite::Result<T> + Send + 'static,
    ) -> Reply<T> {
        let owner = self.owner;
        self.store.database.run(move |file| work(file, owner))
    }

    fn now(&self) -> i64 {
        (self.store.clock)()
    }
}

/// Releases unused space in the file. SQLite may shrink the file later.
fn give_back(file: &Connection) -> rusqlite::Result<()> {
    // Every step releases one page.
    let mut vacuum = file.prepare("PRAGMA incremental_vacuum")?;
    let mut pages = vacuum.query([])?;
    while pages.next()?.is_some() {}
    Ok(())
}

/// Shrinks the file immediately, because the user can see its size.
fn shrink(file: &Connection) -> rusqlite::Result<()> {
    give_back(file)?;
    file.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_millis() as i64)
}

fn millis(time: Duration) -> i64 {
    time.as_millis() as i64
}

fn duration(millis: i64) -> Duration {
    Duration::from_millis(millis.max(0) as u64)
}
