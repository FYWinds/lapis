//! One SQLite file for whoever needs one, and one thread that works with it.

use std::{
    fs, io,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, Mutex, PoisonError, mpsc},
    task::{Context, Poll},
    thread::{self, JoinHandle},
    time::Duration,
};

use futures_channel::oneshot;
use lapis_model::{Error, ErrorKind, Result};
use rusqlite::{
    Connection, ErrorCode, OptionalExtension, Transaction, TransactionBehavior, params,
};

use crate::files;

/// The tables of one part of the program. Several parts share a file by being
/// given to [`Database::open`] together; their tables must have different
/// names.
#[derive(Debug, Clone, Copy)]
pub struct Schema {
    /// Its versions are counted under this name.
    pub name: &'static str,
    /// What leads from each version to the next, beginning with an empty file.
    /// Steps that were released stay as they are; changes are new steps.
    pub steps: &'static [Step],
}

pub type Step = fn(&Transaction<'_>) -> rusqlite::Result<()>;

/// How the file was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opened {
    AsLeft,
    /// It was damaged. A new one was started; the old one is here.
    Replaced(PathBuf),
    /// It cannot be used, for example because a newer version of the program
    /// has changed it. It was not touched. Everything works, but is forgotten
    /// at the end.
    InMemory(Arc<str>),
}

/// Work is done in the order it is handed in, on a thread of its own, so none
/// of it should take long: what is large goes in small parts. Clones share the
/// file; the last one to be dropped waits until everything is done.
#[derive(Clone)]
pub struct Database(Arc<Inner>);

struct Inner {
    /// Taken when dropped.
    jobs: Option<mpsc::Sender<Job>>,
    thread: Option<JoinHandle<()>>,
    opened: Arc<Mutex<Opened>>,
}

/// Returns whether the file turned out to be damaged.
type Job = Box<dyn FnOnce(&mut Connection) -> bool + Send>;

impl Database {
    /// Does not wait until the file is open. If its tables are of an older
    /// version they are brought up to date, all of them or none.
    pub fn open(path: impl Into<PathBuf>, schemas: impl Into<Vec<Schema>>) -> Self {
        let (path, schemas) = (path.into(), schemas.into());
        let opened = Arc::new(Mutex::new(Opened::AsLeft));
        let (jobs, queue) = mpsc::channel::<Job>();
        let thread = thread::Builder::new()
            .name("lapis database".into())
            .spawn({
                let opened = opened.clone();
                let tell = move |state: Opened| {
                    *opened.lock().unwrap_or_else(PoisonError::into_inner) = state;
                };
                move || work(&path, &schemas, &queue, tell)
            })
            .expect("a thread");
        Self(Arc::new(Inner {
            jobs: Some(jobs),
            thread: Some(thread),
            opened,
        }))
    }

    /// How the file was found, or what became of it since.
    pub fn opened(&self) -> Reply<Opened> {
        let opened = self.0.opened.clone();
        self.run(move |_| {
            let opened = opened.lock().unwrap_or_else(PoisonError::into_inner);
            Ok(opened.clone())
        })
    }

    /// Does something with the file. It happens whether or not anybody waits
    /// for the reply.
    pub fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Connection) -> rusqlite::Result<T> + Send + 'static,
    ) -> Reply<T> {
        let (sender, receiver) = oneshot::channel();
        let job: Job = Box::new(move |connection| {
            let result = work(connection);
            let damaged = result.as_ref().is_err_and(is_damage);
            let _ = sender.send(result.map_err(|error| {
                log::warn!("the database: {error}");
                failure(error.to_string())
            }));
            damaged
        });
        if let Some(jobs) = &self.0.jobs {
            // If the thread is gone, so is the sender of the reply.
            let _ = jobs.send(job);
        }
        Reply(receiver)
    }

    /// Everything handed in before is done and in the file.
    pub fn flush(&self) -> Reply<()> {
        self.run(|connection| {
            // The main file may be behind; that is made up for when it is
            // opened. This is about the system losing power.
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

/// What became of something the database was asked to do. Can be awaited on any
/// executor, and just as well be dropped. Fails with
/// [`Storage`](ErrorKind::Storage).
#[derive(Debug)]
pub struct Reply<T>(oneshot::Receiver<Result<T>>);

impl<T> Future for Reply<T> {
    type Output = Result<T>;

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Result<T>> {
        let answer = Pin::new(&mut self.0).poll(context);
        answer.map(|answer| answer.unwrap_or_else(|_| Err(failure("the database is closed"))))
    }
}

fn failure(detail: impl Into<Arc<str>>) -> Error {
    Error::new(ErrorKind::Storage, detail)
}

fn work(path: &Path, schemas: &[Schema], jobs: &mpsc::Receiver<Job>, tell: impl Fn(Opened)) {
    let (mut connection, opened) = open(path, schemas);
    tell(opened);
    for job in jobs {
        if job(&mut connection) && connection.path().is_some_and(|path| !path.is_empty()) {
            // Windows does not move a file that is open.
            drop(connection);
            let (next, opened) = start_over(path, schemas);
            tell(opened);
            connection = next;
        }
    }
}

fn open(path: &Path, schemas: &[Schema]) -> (Connection, Opened) {
    match connect(path, schemas) {
        Ok(connection) => (connection, Opened::AsLeft),
        Err(Trouble::Damaged) => start_over(path, schemas),
        Err(Trouble::Other(why)) => in_memory(schemas, why),
    }
}

fn start_over(path: &Path, schemas: &[Schema]) -> (Connection, Opened) {
    let backup = match put_aside(path) {
        Ok(backup) => backup,
        Err(error) => return in_memory(schemas, error.to_string()),
    };
    log::warn!("the database is damaged; the file is kept beside a new one");
    match connect(path, schemas) {
        Ok(connection) => (connection, Opened::Replaced(backup)),
        Err(Trouble::Damaged) => in_memory(schemas, "damaged again".into()),
        Err(Trouble::Other(why)) => in_memory(schemas, why),
    }
}

fn in_memory(schemas: &[Schema], why: String) -> (Connection, Opened) {
    log::error!("nothing will be kept, the database cannot be used: {why}");
    let connection = connect(Path::new(":memory:"), schemas);
    let Ok(connection) = connection else {
        panic!("the tables cannot be made");
    };
    (connection, Opened::InMemory(why.into()))
}

fn put_aside(path: &Path) -> io::Result<PathBuf> {
    let backup = files::backup_of(path);
    // The main file goes last: a log without it would be taken for the one of
    // the file that follows.
    for suffix in ["-wal", "-shm", ""] {
        let beside = |path: &Path| {
            let mut name = path.as_os_str().to_owned();
            name.push(suffix);
            PathBuf::from(name)
        };
        match fs::rename(beside(path), beside(&backup)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound && !suffix.is_empty() => {}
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
        // If this fails, so does the next step, and that says more.
        let _ = fs::create_dir_all(dir);
    }
    let mut connection = Connection::open(path)?;
    connection.busy_timeout(Duration::from_secs(5))?;
    // Only works before there is anything in the file, the journal mode
    // included.
    connection.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
    // With a write-ahead log a small change is one small write, without waiting
    // for the disk. Losing power can cost the last changes, but not more.
    connection.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
    connection.pragma_update(None, "synchronous", "NORMAL")?;
    upgrade(&mut connection, schemas)?;
    Ok(connection)
}

fn upgrade(connection: &mut Connection, schemas: &[Schema]) -> std::result::Result<(), Trouble> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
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
                "\"{name}\" has version {version}, which is newer than this program"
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
        // It works all the same.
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
            panic!("it was taken for a database");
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
        // The beginning, with the list of the tables, stays.
        let mut bytes = fs::read(&path).unwrap();
        let from = bytes.len() / 2;
        bytes[from..].fill(0xff);
        fs::write(&path, bytes).unwrap();

        let database = Database::open(&path, [schema(&[FIRST])]);
        assert_eq!(block_on(database.opened()), Ok(Opened::AsLeft));
        assert!(sum(&database, SUM).is_err());
        assert_eq!(sum(&database, SUM), Ok(None));
        assert!(matches!(
            block_on(database.opened()),
            Ok(Opened::Replaced(_))
        ));
    }

    #[test]
    fn losing_power_costs_no_more_than_the_last_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        let database = Database::open(&path, [schema(&[FIRST])]);
        insert(&database, 1).unwrap();
        insert(&database, 2).unwrap();
        // How the files are in the middle of another change.
        let cut = dir.path().join("cut.db");
        block_on(database.run({
            let (path, cut) = (path.clone(), cut.clone());
            move |file| {
                let change = file.transaction()?;
                change.execute("UPDATE a SET x = 100", [])?;
                fs::copy(&path, &cut).unwrap();
                let log = fs::read(path.with_extension("db-wal")).unwrap();
                fs::write(cut.with_extension("db-wal"), log).unwrap();
                change.rollback()
            }
        }))
        .unwrap();
        assert_eq!(
            sum(&Database::open(&cut, [schema(&[FIRST])]), SUM),
            Ok(Some(3))
        );

        // The end of the log did not get to the disk.
        let torn = dir.path().join("torn.db");
        fs::copy(&path, &torn).unwrap();
        let mut log = fs::read(path.with_extension("db-wal")).unwrap();
        log.truncate(log.len() - 100);
        fs::write(torn.with_extension("db-wal"), log).unwrap();
        let database = Database::open(&torn, [schema(&[FIRST])]);
        assert_eq!(sum(&database, SUM), Ok(Some(1)));
        assert_eq!(block_on(database.opened()), Ok(Opened::AsLeft));
    }
}
