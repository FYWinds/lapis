//! Tables that map an id to a JSON record.

use lapis_store::{
    Database, Opened, Reply,
    rusqlite::{self, Connection},
};
use serde::{Serialize, de::DeserializeOwned};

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

/// Serializes one record.
pub(crate) fn text(id: u64, row: &impl Serialize) -> Option<String> {
    serde_json::to_string(row)
        .inspect_err(|error| log::error!("record {id} could not be serialized: {error}"))
        .ok()
}

pub(crate) fn texts<'a, T: Serialize + 'a>(rows: impl Iterator<Item = (u64, &'a T)>) -> Records {
    rows.filter_map(|(id, row)| Some((id, text(id, row)?)))
        .collect()
}

/// Returns `None` for a record that cannot be parsed. It stays in the database.
pub(crate) fn parse<T: DeserializeOwned>(id: u64, record: &str) -> Option<T> {
    serde_json::from_str(record)
        .inspect_err(|error| log::warn!("record {id} could not be parsed: {error}"))
        .ok()
}

pub(crate) fn save(database: &Database, table: &'static str, rows: Records) -> Reply<()> {
    database.run(move |file| {
        let change = file.transaction()?;
        for (id, record) in &rows {
            put(&change, table, *id, record)?;
        }
        change.commit()
    })
}

pub(crate) fn forget(database: &Database, table: &'static str, ids: Vec<u64>) -> Reply<()> {
    database.run(move |file| {
        let change = file.transaction()?;
        for id in ids {
            delete(&change, table, id)?;
        }
        change.commit()
    })
}

/// Loads the saved records and reports how the database was opened.
pub(crate) async fn load<T: Send + 'static>(
    database: &Database,
    read: fn(&mut Connection) -> rusqlite::Result<T>,
) -> (Option<T>, Opened) {
    let mut loaded = database.run(read).await;
    if loaded.is_err() {
        // The first attempt may have found the file damaged, in which case it has
        // been replaced by now.
        loaded = database.run(read).await;
    }
    let opened = database.opened().await.unwrap_or(Opened::AsLeft);
    (loaded.ok(), opened)
}

/// Older versions stored albums and artists without an id with the id 0.
pub(crate) fn without_zeros(file: &Connection, table: &str) -> rusqlite::Result<()> {
    file.execute_batch(&format!(
        r#"UPDATE {table} SET record = replace(replace(replace(record,
            '"album":{{"id":0,', '"album":{{"id":null,'),
            '[{{"id":0,"name":', '[{{"id":null,"name":'),
            '}},{{"id":0,"name":', '}},{{"id":null,"name":')"#
    ))
}
