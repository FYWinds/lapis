//! An SQLite file that can be shared, and the thread that accesses it.

use std::{
    fs, io,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    task::{Context, Poll},
    thread::{self, JoinHandle},
    time::Duration,
};

use futures_channel::oneshot;
use lapis_disk::{Signal, backup_path};
use lapis_model::{Error, ErrorKind, Result};
use rusqlite::{
    Connection, ErrorCode, OptionalExtension, Transaction, TransactionBehavior, params,
};

/// The tables of one part of the program. Several parts can share a file if they
/// are passed to [`Database::open`] together. Their tables must have different
/// names.
#[derive(Debug, Clone, Copy)]
pub struct Schema {
    /// The version of the tables is stored under this name.
    pub name: &'static str,
    /// The migrations from each version to the next, starting with an empty
    /// file. Released steps must not be changed. Add a new step instead.
    pub steps: &'static [Step],
}

pub type Step = fn(&Transaction<'_>) -> rusqlite::Result<()>;

/// The state of the file when it was opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opened {
    AsLeft,
    /// The file was damaged and has been replaced. The old one is at this path.
    Replaced(PathBuf),
    /// The file cannot be used, for example because a newer version of the
    /// program has changed it. It was not modified. Everything works, but no
    /// data is saved.
    InMemory(Arc<str>),
}

/// Jobs run in the order they are submitted, on a separate thread. None of them
/// should take long, so split large ones into small parts. Clones share the
/// file. Dropping the last one waits until all jobs are done.
#[derive(Clone)]
pub struct Database(Arc<Inner>);

struct Inner {
    /// Only `None` while this is being dropped.
    jobs: Option<mpsc::Sender<Job>>,
    thread: Option<JoinHandle<()>>,
    status: Arc<Status>,
}

struct Status {
    opened: Mutex<Opened>,
    /// See [`Database::generation`].
    generation: AtomicU64,
    replaced: Signal,
}

impl Status {
    fn set(&self, opened: Opened) {
        *self.opened.lock().unwrap_or_else(PoisonError::into_inner) = opened;
    }
}

/// What to do with a damaged file.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Damaged {
    Keep,
    /// All data in it can be loaded again.
    Delete,
}

/// Returns whether the file turned out to be damaged.
type Job = Box<dyn FnOnce(&mut Connection) -> bool + Send>;

impl Database {
    /// Does not wait until the file is open. Tables of an older version are
    /// upgraded, either all of them or none.
    pub fn open(path: impl Into<PathBuf>, schemas: impl Into<Vec<Schema>>) -> Self {
        Self::start(path.into(), schemas.into(), Damaged::Keep)
    }

    /// For data that can be loaded again: a damaged file is deleted.
    pub(crate) fn open_cache(path: PathBuf, schema: Schema) -> Self {
        Self::start(path, vec![schema], Damaged::Delete)
    }

    fn start(path: PathBuf, schemas: Vec<Schema>, damaged: Damaged) -> Self {
        let status = Arc::new(Status {
            opened: Mutex::new(Opened::AsLeft),
            generation: AtomicU64::new(0),
            replaced: Signal::new(),
        });
        let (jobs, queue) = mpsc::channel::<Job>();
        let place = Place {
            path,
            schemas,
            damaged,
        };
        let thread = thread::Builder::new()
            .name("lapis database".into())
            .spawn({
                let status = status.clone();
                move || work(&place, &queue, &status)
            })
            .expect("cannot start the database thread");
        Self(Arc::new(Inner {
            jobs: Some(jobs),
            thread: Some(thread),
            status,
        }))
    }

    /// Returns the state of the file, including any damage found since it was
    /// opened.
    pub fn opened(&self) -> Reply<Opened> {
        let status = self.0.status.clone();
        self.run(move |_| {
            let opened = status.opened.lock().unwrap_or_else(PoisonError::into_inner);
            Ok(opened.clone())
        })
    }

    /// Returns how many times the file was found damaged while in use and was
    /// replaced with an empty one. A caller that has a copy of the data can then
    /// write it again: jobs submitted after reading this number run on the file
    /// it counts, or on a later one. A file that was already damaged when it was
    /// opened does not count.
    pub fn generation(&self) -> u64 {
        self.0.status.generation.load(Ordering::Acquire)
    }

    /// Waits until [`Self::generation`] is greater than `after`. Returns false if
    /// that can no longer happen because the last [`Database`] was dropped. Does
    /// not keep the database alive.
    pub fn replaced(&self, after: u64) -> impl Future<Output = bool> + Send + use<> {
        let status = Arc::downgrade(&self.0.status);
        let mut watch = self.0.status.replaced.watch();
        async move {
            loop {
                let status = status.upgrade();
                let now = status.map(|status| status.generation.load(Ordering::Acquire));
                if now.is_some_and(|now| now > after) {
                    return true;
                }
                if !watch.changed().await {
                    return false;
                }
            }
        }
    }

    /// Runs a job on the file. It runs even if the reply is dropped.
    pub fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Connection) -> rusqlite::Result<T> + Send + 'static,
    ) -> Reply<T> {
        let (sender, receiver) = oneshot::channel();
        let job: Job = Box::new(move |connection| {
            let result = work(connection);
            let damaged = result.as_ref().is_err_and(is_damage);
            let _ = sender.send(result.map_err(|error| {
                log::warn!("database error: {error}");
                failure(error.to_string())
            }));
            damaged
        });
        if let Some(jobs) = &self.0.jobs {
            // If the thread is gone, the sender of the reply was dropped too.
            let _ = jobs.send(job);
        }
        Reply(Waiting::For(receiver))
    }

    /// Completes when all previously submitted jobs are done and in the file.
    pub fn flush(&self) -> Reply<()> {
        self.run(|connection| {
            // The main file may be behind the write-ahead log, which SQLite
            // applies when it opens the file. The checkpoint protects against a
            // power failure.
            connection.query_row("PRAGMA wal_checkpoint(FULL)", [], |_| Ok(()))
        })
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.jobs = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The result of a job. Can be awaited on any executor, or dropped. Fails with
/// [`Storage`](ErrorKind::Storage).
pub struct Reply<T>(Waiting<T>);

enum Waiting<T> {
    For(oneshot::Receiver<Result<T>>),
    /// The combined result of several jobs.
    Several(Pin<Box<dyn Future<Output = Result<T>> + Send>>),
}

impl<T> Reply<T> {
    /// Jobs that have to run in any case must already be submitted.
    pub(crate) fn several(replies: impl Future<Output = Result<T>> + Send + 'static) -> Self {
        Self(Waiting::Several(Box::pin(replies)))
    }
}

impl<T> Future for Reply<T> {
    type Output = Result<T>;

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Result<T>> {
        match &mut self.0 {
            Waiting::For(receiver) => Pin::new(receiver)
                .poll(context)
                .map(|answer| answer.unwrap_or_else(|_| Err(failure("the database is closed")))),
            Waiting::Several(replies) => replies.as_mut().poll(context),
        }
    }
}

fn failure(detail: impl Into<Arc<str>>) -> Error {
    Error::new(ErrorKind::Storage, detail)
}

fn work(place: &Place, jobs: &mpsc::Receiver<Job>, status: &Status) {
    let (mut connection, opened) = place.open();
    status.set(opened);
    for job in jobs {
        if job(&mut connection) && connection.path().is_some_and(|path| !path.is_empty()) {
            // Windows cannot rename a file that is open.
            drop(connection);
            let (next, opened) = place.start_over();
            connection = next;
            status.set(opened);
            status.generation.fetch_add(1, Ordering::Release);
            status.replaced.notify();
        }
    }
}

/// The location of a database and the tables it should have.
struct Place {
    path: PathBuf,
    schemas: Vec<Schema>,
    damaged: Damaged,
}

impl Place {
    fn open(&self) -> (Connection, Opened) {
        match connect(&self.path, &self.schemas) {
            Ok(connection) => (connection, Opened::AsLeft),
            Err(Trouble::Damaged) => self.start_over(),
            Err(Trouble::Other(why)) => self.in_memory(why),
        }
    }

    fn start_over(&self) -> (Connection, Opened) {
        let backup = match put_aside(&self.path) {
            Ok(backup) => backup,
            Err(error) => return self.in_memory(error.to_string()),
        };
        if self.damaged == Damaged::Delete {
            log::warn!("the cache is damaged and will be recreated");
            for file in PARTS.map(|part| beside(&backup, part)) {
                let _ = fs::remove_file(file);
            }
        } else {
            log::warn!("the database is damaged; it was renamed and a new one is created");
        }
        match connect(&self.path, &self.schemas) {
            Ok(connection) => (connection, Opened::Replaced(backup)),
            Err(Trouble::Damaged) => self.in_memory("the new file is damaged as well".into()),
            Err(Trouble::Other(why)) => self.in_memory(why),
        }
    }

    fn in_memory(&self, why: String) -> (Connection, Opened) {
        log::error!("the database cannot be used, so nothing will be saved: {why}");
        let connection = connect(Path::new(":memory:"), &self.schemas);
        let Ok(connection) = connection else {
            panic!("cannot create the tables in memory");
        };
        (connection, Opened::InMemory(why.into()))
    }
}

/// The suffixes of the files that SQLite creates. The main file is last, because
/// SQLite would apply a leftover log to the next file with the same name.
const PARTS: [&str; 3] = ["-wal", "-shm", ""];

fn beside(path: &Path, part: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(part);
    name.into()
}

fn put_aside(path: &Path) -> io::Result<PathBuf> {
    let backup = backup_path(path);
    for part in PARTS {
        match fs::rename(beside(path, part), beside(&backup, part)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound && !part.is_empty() => {}
            result => result?,
        }
    }
    Ok(backup)
}

enum Trouble {
    Damaged,
    Other(String),
}

impl From<rusqlite::Error> for Trouble {
    fn from(error: rusqlite::Error) -> Self {
        if is_damage(&error) {
            Self::Damaged
        } else {
            Self::Other(error.to_string())
        }
    }
}

fn is_damage(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
    )
}

fn connect(path: &Path, schemas: &[Schema]) -> std::result::Result<Connection, Trouble> {
    if let Some(dir) = path.parent() {
        // If this fails, so does the next step, with a better error message.
        let _ = fs::create_dir_all(dir);
    }
    let mut connection = Connection::open(path)?;
    connection.busy_timeout(Duration::from_secs(5))?;
    // By default, a transaction that reads first and then writes fails
    // immediately if another connection is writing. This way it waits.
    connection.set_transaction_behavior(TransactionBehavior::Immediate);
    // Only works while the file is empty, so it has to come before the journal
    // mode.
    connection.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
    // With a write-ahead log, a small change is one small write that does not
    // wait for the disk. A power failure can only lose the most recent changes.
    connection.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
    connection.pragma_update(None, "synchronous", "NORMAL")?;
    upgrade(&mut connection, schemas)?;
    Ok(connection)
}

fn upgrade(connection: &mut Connection, schemas: &[Schema]) -> std::result::Result<(), Trouble> {
    let transaction = connection.transaction()?;
    transaction.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_versions (
            name TEXT NOT NULL PRIMARY KEY,
            version INTEGER NOT NULL
        ) WITHOUT ROWID",
    )?;
    for schema in schemas {
        let version = transaction
            .query_row(
                "SELECT version FROM schema_versions WHERE name = ?",
                [schema.name],
                |row| row.get::<_, u32>(0),
            )
            .optional()?
            .unwrap_or(0) as usize;
        let Some(steps) = schema.steps.get(version..) else {
            let name = schema.name;
            return Err(Trouble::Other(format!(
                "\"{name}\" has version {version}, which is newer than this program supports"
            )));
        };
        for step in steps {
            step(&transaction)?;
        }
        if !steps.is_empty() {
            transaction.execute(
                "INSERT INTO schema_versions VALUES (?, ?)
                 ON CONFLICT DO UPDATE SET version = excluded.version",
                params![schema.name, schema.steps.len() as u32],
            )?;
        }
    }
    transaction.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use futures_lite::future::block_on;

    use super::*;

    const FIRST: Step = |file| file.execute_batch("CREATE TABLE a (x INTEGER)");
    const SECOND: Step =
        |file| file.execute_batch("ALTER TABLE a ADD COLUMN y INTEGER; UPDATE a SET y = x * 2");
    const WRONG: Step = |file| file.execute_batch("DELETE FROM a; SELECT * FROM nowhere");
    const OTHER: Step = |file| file.execute_batch("CREATE TABLE b (z INTEGER)");

    fn schema(steps: &'static [Step]) -> Schema {
        Schema { name: "a", steps }
    }

    fn insert(database: &Database, x: i64) -> Result<()> {
        block_on(database.run(move |file| {
            file.execute("INSERT INTO a (x) VALUES (?)", [x])?;
            Ok(())
        }))
    }

    fn sum(database: &Database, sql: &'static str) -> Result<Option<i64>> {
        block_on(database.run(move |file| file.query_row(sql, [], |row| row.get(0))))
    }

    const SUM: &str = "SELECT sum(x) FROM a";

    #[test]
    fn tables_are_brought_up_to_date_and_parts_share_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("inner/test.db");
        let old = Database::open(&path, [schema(&[FIRST])]);
        insert(&old, 21).unwrap();
        drop(old);

        const B: Schema = Schema {
            name: "b",
            steps: &[OTHER],
        };
        for _ in 0..2 {
            let new = Database::open(&path, [schema(&[FIRST, SECOND]), B]);
            assert_eq!(block_on(new.opened()), Ok(Opened::AsLeft));
            assert_eq!(sum(&new, "SELECT sum(y) FROM a"), Ok(Some(42)));
            assert_eq!(sum(&new, "SELECT count(*) FROM b"), Ok(Some(0)));
        }
    }

    #[test]
    fn a_failed_upgrade_or_a_newer_file_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        let now = [schema(&[FIRST, SECOND])];
        insert(&Database::open(&path, now), 1).unwrap();

        const FAILING: &[Step] = &[FIRST, SECOND, WRONG];
        assert!(matches!(
            upgrade(&mut Connection::open(&path).unwrap(), &[schema(FAILING)]),
            Err(Trouble::Other(_))
        ));
        assert_eq!(sum(&Database::open(&path, now), SUM), Ok(Some(1)));

        let older = Database::open(&path, [schema(&[FIRST])]);
        assert!(matches!(block_on(older.opened()), Ok(Opened::InMemory(_))));
        // It still works in memory.
        insert(&older, 5).unwrap();
        assert_eq!(sum(&older, SUM), Ok(Some(5)));
        drop(older);
        assert_eq!(sum(&Database::open(&path, now), SUM), Ok(Some(1)));
    }

    #[test]
    fn a_damaged_file_is_put_aside() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        let garbage = [7; 10_000];
        fs::write(&path, garbage).unwrap();
        let database = Database::open(&path, [schema(&[FIRST])]);
        let Ok(Opened::Replaced(backup)) = block_on(database.opened()) else {
            panic!("the garbage was accepted as a database");
        };
        assert_eq!(fs::read(backup).unwrap(), garbage);
        insert(&database, 3).unwrap();
        drop(database);
        let database = Database::open(&path, [schema(&[FIRST])]);
        assert_eq!(block_on(database.opened()), Ok(Opened::AsLeft));
        assert_eq!(sum(&database, SUM), Ok(Some(3)));
    }

    #[test]
    fn damage_that_shows_later_is_repaired_on_the_way() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        let database = Database::open(&path, [schema(&[FIRST])]);
        for x in 0..2000 {
            drop(database.run(move |file| file.execute("INSERT INTO a VALUES (?)", [x])));
        }
        drop(database);
        // The beginning, which contains the list of tables, stays intact.
        let mut bytes = fs::read(&path).unwrap();
        let from = bytes.len() / 2;
        bytes[from..].fill(0xff);
        fs::write(&path, bytes).unwrap();

        let database = Database::open(&path, [schema(&[FIRST])]);
        assert_eq!(block_on(database.opened()), Ok(Opened::AsLeft));
        assert_eq!(database.generation(), 0);
        let replaced = database.replaced(0);
        assert!(sum(&database, SUM).is_err());
        assert_eq!(sum(&database, SUM), Ok(None));
        assert_eq!(database.generation(), 1);
        assert!(block_on(replaced));
        assert!(matches!(
            block_on(database.opened()),
            Ok(Opened::Replaced(_))
        ));
        let again = database.replaced(1);
        drop(database);
        assert!(!block_on(again));
    }
}
