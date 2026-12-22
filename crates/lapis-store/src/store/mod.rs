//! What was searched, heard and seen.

mod cache;
mod layout;
mod listening;
mod progress;
mod queue;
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

pub use cache::{CacheKey, Cached};
pub use layout::{HomeShelf, HomeTile, Layout, Pin, ShelfPlace, SidebarSection};
pub use listening::SongPlays;
pub use progress::{EpisodeProgress, ListFace, ListProgress, ListSpot, UnfinishedEpisode};
pub use queue::SavedQueue;
pub use searches::PastSearch;
pub use seen::{Collected, CollectedState, Update};

use crate::{Database, Reply, Schema};

/// The tables of [`Store`].
pub const SCHEMA: Schema = Schema {
    name: "store",
    steps: &[|file| file.execute_batch(include_str!("schema.sql"))],
};

/// What can be had from the service again is in a file of its own: it is most of
/// what is written, and if that file is damaged nothing is lost.
const CACHE: Schema = Schema {
    name: "cache",
    steps: &[
        |file| file.execute_batch(include_str!("cache.sql")),
        // From when albums and artists without a number had a zero there.
        |file| file.execute_batch(r#"DELETE FROM cache WHERE instr(data, '{"id":0,"name":')"#),
    ],
};

/// All other tables that have an owner.
const OWNED: [&str; 8] = [
    "searches",
    "episodes",
    "lists",
    "plays",
    "queues",
    "queue_positions",
    "seen",
    "layouts",
];

/// Milliseconds since the epoch.
type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

/// Clones share everything.
#[derive(Clone)]
pub struct Store {
    database: Database,
    cache: Database,
    clock: Clock,
    /// Bytes.
    cache_limit: u64,
}

impl Store {
    /// Uses `lapis.db` and `cache.db` in `dir`.
    pub fn open(dir: impl AsRef<Path>) -> Self {
        let dir = dir.as_ref();
        Self::new(Database::open(dir.join("lapis.db"), [SCHEMA]), dir)
    }

    /// Uses a file that others use, too. It has to be opened with [`SCHEMA`].
    /// The cache is still `cache.db` in `dir`.
    pub fn new(database: Database, dir: impl AsRef<Path>) -> Self {
        Self {
            database,
            cache: Database::open_cache(dir.as_ref().join("cache.db"), CACHE),
            clock: Arc::new(now),
            cache_limit: 64 << 20,
        }
    }

    /// The most the cache may take, in bytes and for all accounts together. It
    /// is 64 MiB otherwise.
    pub fn with_cache_limit(self, limit: u64) -> Self {
        Self {
            cache_limit: limit,
            ..self
        }
    }

    #[cfg(test)]
    fn with_clock(self, clock: Clock) -> Self {
        Self { clock, ..self }
    }

    pub fn database(&self) -> &Database {
        &self.database
    }

    /// What belongs to an account, or to nobody while nobody is signed in.
    /// After a change of account, ask for another one.
    pub fn profile(&self, account: Option<UserId>) -> Profile {
        Profile {
            store: self.clone(),
            owner: account.map_or(0, |id| id.0 as i64),
        }
    }

    /// How much the cached content of all accounts takes, in bytes.
    pub fn cache_size(&self) -> Reply<u64> {
        self.cache.run(|file| cache::size(file))
    }

    /// For all accounts. Nothing is lost that cannot be loaded again.
    pub fn clear_cache(&self) -> Reply<()> {
        self.cache.run(|file| {
            file.execute("DELETE FROM cache", [])?;
            shrink(file)
        })
    }
}

/// What lapis remembers for one account. It cannot see what is there for
/// others. Clones are the same.
///
/// Changes happen in the order they are asked for, whether or not anybody waits
/// for the reply.
#[derive(Clone)]
pub struct Profile {
    store: Store,
    owner: i64,
}

impl Profile {
    /// Whose it is, unless nobody is signed in.
    pub fn user(&self) -> Option<UserId> {
        (self.owner != 0).then_some(UserId(self.owner as u64))
    }

    /// Forgets everything about this account. The settings are not part of it.
    pub fn erase(&self) -> Reply<()> {
        let owner = self.owner;
        let records = self.store.database.run(move |file| {
            let change = file.transaction()?;
            for table in OWNED {
                change.execute(&format!("DELETE FROM {table} WHERE owner = ?"), [owner])?;
            }
            change.commit()?;
            shrink(file)
        });
        let cache = self.store.cache.run(move |file| {
            file.execute("DELETE FROM cache WHERE owner = ?", [owner])?;
            shrink(file)
        });
        Reply::several(async move { records.await.and(cache.await) })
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

/// Makes the file smaller by what is no longer used, as soon as SQLite gets
/// around to it.
fn give_back(file: &Connection) -> rusqlite::Result<()> {
    // Every step gives back one page.
    let mut vacuum = file.prepare("PRAGMA incremental_vacuum")?;
    let mut pages = vacuum.query([])?;
    while pages.next()?.is_some() {}
    Ok(())
}

/// Makes the file smaller now: somebody is looking.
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
