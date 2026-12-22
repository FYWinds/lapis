//! Tables of an id and what is written down about it.

use lapis_store::{
    Database, Opened,
    rusqlite::{self, Connection},
};

pub(crate) type Records = Vec<(u64, String)>;

pub(crate) fn all(file: &Connection, table: &str) -> rusqlite::Result<Records> {
    let mut statement = file.prepare(&format!("SELECT id, record FROM {table}"))?;
    let rows = statement.query_map([], |row| Ok((row.get::<_, i64>(0)? as u64, row.get(1)?)))?;
    rows.collect()
}

pub(crate) fn put(file: &Connection, table: &str, id: u64, record: &str) -> rusqlite::Result<()> {
    let insert = format!("INSERT OR REPLACE INTO {table} VALUES (?, ?)");
    file.prepare_cached(&insert)?.execute((id as i64, record))?;
    Ok(())
}

pub(crate) fn delete(file: &Connection, table: &str, id: u64) -> rusqlite::Result<()> {
    let delete = format!("DELETE FROM {table} WHERE id = ?");
    file.prepare_cached(&delete)?.execute([id as i64])?;
    Ok(())
}

/// Reads what was written down the last time, and tells how the file was found.
pub(crate) async fn load<T: Send + 'static>(
    database: &Database,
    read: fn(&mut Connection) -> rusqlite::Result<T>,
) -> (Option<T>, Opened) {
    let mut loaded = database.run(read).await;
    if loaded.is_err() {
        // The first try may have found out that the file is damaged. There is
        // another one now.
        loaded = database.run(read).await;
    }
    let opened = database.opened().await.unwrap_or(Opened::AsLeft);
    (loaded.ok(), opened)
}
