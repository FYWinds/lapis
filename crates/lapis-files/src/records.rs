//! Tables of an id and what is written down about it.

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

/// How one of them is written down.
pub(crate) fn text(id: u64, row: &impl Serialize) -> Option<String> {
    serde_json::to_string(row)
        .inspect_err(|error| log::error!("record {id} is not written down: {error}"))
        .ok()
}

pub(crate) fn texts<'a, T: Serialize + 'a>(rows: impl Iterator<Item = (u64, &'a T)>) -> Records {
    rows.filter_map(|(id, row)| Some((id, text(id, row)?)))
        .collect()
}

/// `None` for one that is not understood. It stays as it is.
pub(crate) fn parse<T: DeserializeOwned>(id: u64, record: &str) -> Option<T> {
    serde_json::from_str(record)
        .inspect_err(|error| log::warn!("record {id} is not understood: {error}"))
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

/// Albums and artists without a number once had a zero there.
pub(crate) fn without_zeros(file: &Connection, table: &str) -> rusqlite::Result<()> {
    file.execute_batch(&format!(
        r#"UPDATE {table} SET record = replace(replace(replace(record,
            '"album":{{"id":0,', '"album":{{"id":null,'),
            '[{{"id":0,"name":', '[{{"id":null,"name":'),
            '}},{{"id":0,"name":', '}},{{"id":null,"name":')"#
    ))
}

#[cfg(test)]
mod tests {
    use lapis_model::Song;

    use super::*;
    use crate::testing;

    #[test]
    fn songs_from_before_have_no_number_instead_of_zero() {
        let mut song = testing::song(1, "a");
        let known = song.artists[0].clone();
        let mut nobody = known.clone();
        nobody.id = None;
        song.artists = [nobody.clone(), known, nobody].into();
        song.album.id = None;
        let json = serde_json::to_string(&song).unwrap();
        let old = json.replace("\"id\":null", "\"id\":0");
        assert_ne!(old, json);

        let file = Connection::open_in_memory().unwrap();
        file.execute_batch("CREATE TABLE a (id INTEGER PRIMARY KEY, record TEXT)")
            .unwrap();
        put(&file, "a", 1, &old).unwrap();
        without_zeros(&file, "a").unwrap();
        let record = &all(&file, "a").unwrap()[0].1;
        assert_eq!(serde_json::from_str::<Song>(record).unwrap(), song);
    }
}
