//! Tracks which songs in the account's own playlists can be played, to tell the
//! user when that changes.
//!
//! The first answer for a song is only the starting point. A later one that
//! differs has to be confirmed by another before it counts as a change. What
//! can be played also depends on the account and on the country, so changes
//! that these explain are not reported:
//!
//! - Songs that need a membership are ignored, and so are those that only a file
//!   in the cloud drive makes playable, see [`observed`].
//! - After the setting for the address was changed, the next answer is a new
//!   starting point.
//! - Songs of many artists changing together points to another country or a
//!   problem of the service, see [`is_mass_change`].

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use lapis_model::{Access, Block, Playability, Song, SongId, Tag};
use rusqlite::{Connection, OptionalExtension, params};

use super::{Profile, duration, millis};
use crate::Reply;

const HOUR: i64 = 60 * 60 * 1000;
const DAY: i64 = 24 * HOUR;
/// How old the last answer for a song can be before the service is asked again.
const FRESH: i64 = 7 * DAY;
/// How long a change must last before it counts.
const CONFIRMED: i64 = 12 * HOUR;
/// The same if the service goes by the real address of the user, who may only be
/// abroad for a few days.
const CONFIRMED_ANYWHERE: i64 = 7 * DAY;
/// A mass change that lasts this long is accepted without being reported.
const NORMAL: i64 = 30 * DAY;

/// Whether a song can be played, as far as it does not depend on a membership.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability {
    Playable,
    Blocked(Block),
    /// The song is no longer in the catalog.
    Missing,
}

impl Availability {
    /// These numbers are stored in the file and must not change.
    fn number(self) -> i64 {
        match self {
            Self::Playable => 0,
            Self::Blocked(Block::NoCopyright) => 1,
            Self::Blocked(Block::Region) => 2,
            Self::Blocked(Block::Payment) => 3,
            Self::Blocked(Block::DownloadOnly) => 4,
            Self::Blocked(Block::Unreleased) => 5,
            Self::Blocked(Block::Unsupported) => 6,
            Self::Blocked(Block::Unknown) => 7,
            Self::Missing => 8,
        }
    }

    fn numbered(number: i64) -> Self {
        match number {
            0 => Self::Playable,
            1 => Self::Blocked(Block::NoCopyright),
            2 => Self::Blocked(Block::Region),
            3 => Self::Blocked(Block::Payment),
            4 => Self::Blocked(Block::DownloadOnly),
            5 => Self::Blocked(Block::Unreleased),
            6 => Self::Blocked(Block::Unsupported),
            8 => Self::Missing,
            _ => Self::Blocked(Block::Unknown),
        }
    }

    pub fn is_playable(self) -> bool {
        self == Self::Playable
    }
}

/// A song that can no longer be played, or can be played again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SongChange {
    pub song: SongId,
    /// From the last answer that contained the song.
    pub title: Arc<str>,
    /// Separated by ` / `.
    pub artists: Arc<str>,
    pub duration: Duration,
    pub now: Availability,
    pub found_at: i64,
}

/// Who asked for songs, as far as it matters for what can be played.
#[derive(Debug, Clone, Copy)]
pub struct Asker {
    pub is_member: bool,
    /// The service was told that the user is in mainland China.
    pub mainland: bool,
}

/// What an answer says about a song. `None` if it depends on something other
/// than the catalog.
fn observed(song: &Song, by: Asker) -> Option<Availability> {
    let access = &song.access;
    let why = match access.play {
        // The answer had no information about the rights.
        Playability::Playable if *access == Access::FREE => return None,
        // Only an excerpt. A member gets one of songs that are sold with their
        // album, others also of songs that need a membership.
        Playability::Playable if access.tag == Some(Tag::Trial) => {
            let sold = Availability::Blocked(Block::Payment);
            return by.is_member.then_some(sold);
        }
        Playability::Playable => return Some(Availability::Playable),
        Playability::Blocked(why) => why,
    };
    let counts = match why {
        Block::Unreleased => false,
        // This is about the address of the user.
        Block::Region => by.mainland,
        // Others need a membership, which may have expired. An album does not
        // come with one.
        Block::Payment if access.tag == Some(Tag::Paid) => true,
        _ => access.greyed,
    };
    counts.then_some(Availability::Blocked(why))
}

/// Whether songs of `changed` artists changing together, out of those of
/// `compared` artists, is too much to be about the songs themselves. The artists
/// are counted because a label can withdraw all songs of an artist at once.
fn is_mass_change(changed: i64, compared: i64) -> bool {
    changed >= 5 && changed * 10 > compared
}

struct Row {
    state: Option<Availability>,
    mainland: Option<bool>,
    pending: Option<(Availability, i64)>,
    found_at: Option<i64>,
}

impl Row {
    /// Applies an answer. `is_bought` is whether the user paid for the song.
    /// Returns whether the song had a change to show and no longer has one.
    fn take(&mut self, now: Availability, is_bought: bool, mainland: bool, at: i64) -> bool {
        let is_same = (self.state).is_some_and(|state| state.is_playable() == now.is_playable());
        let is_comparable = self.state.is_some() && self.mainland == Some(mainland);
        if is_same || !is_comparable || is_bought && now.is_playable() {
            let is_over = !is_same && self.found_at.take().is_some();
            (self.state, self.mainland, self.pending) = (Some(now), Some(mainland), None);
            return is_over;
        }
        let since = self.pending.map_or(at, |(_, since)| since);
        self.pending = Some((now, since));
        false
    }

    /// Forgets what is known about the song. The next answer is a new starting
    /// point. Returns the same as [`Self::take`].
    fn restart(&mut self) -> bool {
        (self.state, self.pending) = (None, None);
        self.found_at.take().is_some()
    }
}

impl Profile {
    /// Starts to track songs. Those that are tracked already stay as they are.
    pub fn watch_songs(&self, songs: Vec<SongId>) -> Reply<()> {
        self.run(move |file, owner| {
            let change = file.transaction()?;
            watch(&change, owner, &songs)?;
            change.commit()
        })
    }

    /// Like [`Self::watch_songs`], and stops tracking all others.
    pub fn watch_only(&self, songs: Vec<SongId>) -> Reply<()> {
        self.run(move |file, owner| {
            let change = file.transaction()?;
            watch(&change, owner, &songs)?;
            let stay: HashSet<i64> = songs.iter().map(|song| song.0 as i64).collect();
            let known: Vec<i64> = change
                .prepare_cached("SELECT song FROM availability WHERE owner = ?")?
                .query_map([owner], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for song in known.into_iter().filter(|song| !stay.contains(song)) {
                change
                    .prepare_cached("DELETE FROM availability WHERE owner = ? AND song = ?")?
                    .execute([owner, song])?;
            }
            change.commit()
        })
    }

    /// The tracked songs that the service should be asked about.
    pub fn unchecked_songs(&self) -> Reply<Vec<SongId>> {
        let now = self.now();
        self.run(move |file, owner| {
            file.prepare_cached(
                "SELECT song FROM availability WHERE owner = ?1 AND (checked_at < ?2
                 OR checked_at > ?4 OR pending IS NOT NULL AND checked_at < ?3)",
            )?
            .query_map([owner, now - FRESH, now - CONFIRMED, now], |row| {
                Ok(SongId(row.get::<_, i64>(0)? as u64))
            })?
            .collect()
        })
    }

    /// Compares an answer of the service with the previous ones. `asked` are the
    /// requested songs. Returns whether [`Self::song_changes`] changed.
    ///
    /// Songs that are missing only count as gone if the answer is empty.
    /// Otherwise the service may have sent something unreadable for them.
    pub fn check_songs(&self, asked: Vec<SongId>, songs: Vec<Arc<Song>>, by: Asker) -> Reply<bool> {
        let at = self.now();
        self.run(move |file, owner| {
            let change = file.transaction()?;
            let mut is_new = false;
            let songs: HashMap<SongId, &Song> =
                songs.iter().map(|song| (song.id, &**song)).collect();
            for id in asked {
                let song = songs.get(&id).copied();
                if song.is_some() || songs.is_empty() {
                    is_new |= check(&change, (owner, id), song, by, at)?;
                }
            }
            is_new |= confirm(&change, owner, by.mainland, at)?;
            change.commit()?;
            Ok(is_new)
        })
    }

    /// The changes the user has not seen yet, latest first.
    pub fn song_changes(&self) -> Reply<Vec<SongChange>> {
        self.run(|file, owner| {
            file.prepare_cached(
                "SELECT song, title, artists, duration, state, found_at FROM availability
                 WHERE owner = ? AND found_at IS NOT NULL ORDER BY found_at DESC",
            )?
            .query_map([owner], |row| {
                Ok(SongChange {
                    song: SongId(row.get::<_, i64>(0)? as u64),
                    title: row.get(1)?,
                    artists: row.get(2)?,
                    duration: duration(row.get(3)?),
                    now: Availability::numbered(row.get(4)?),
                    found_at: row.get(5)?,
                })
            })?
            .collect()
        })
    }

    /// Removes songs from [`Self::song_changes`] until they change again.
    pub fn dismiss_song_changes(&self, songs: Vec<SongId>) -> Reply<()> {
        self.run(move |file, owner| {
            let change = file.transaction()?;
            for song in songs {
                change
                    .prepare_cached(
                        "UPDATE availability SET found_at = NULL WHERE owner = ? AND song = ?",
                    )?
                    .execute([owner, song.0 as i64])?;
            }
            change.commit()
        })
    }
}

fn watch(file: &Connection, owner: i64, songs: &[SongId]) -> rusqlite::Result<()> {
    let mut add =
        file.prepare_cached("INSERT OR IGNORE INTO availability (owner, song) VALUES (?, ?)")?;
    for song in songs {
        add.execute([owner, song.0 as i64])?;
    }
    Ok(())
}

/// Applies the answer for one song. `song` is `None` if it was missing there.
fn check(
    file: &Connection,
    (owner, id): (i64, SongId),
    song: Option<&Song>,
    by: Asker,
    at: i64,
) -> rusqlite::Result<bool> {
    let row = file
        .prepare_cached(
            "SELECT state, mainland, pending, pending_since, found_at FROM availability
             WHERE owner = ? AND song = ?",
        )?
        .query_row([owner, id.0 as i64], |row| {
            let pending: Option<i64> = row.get(2)?;
            Ok(Row {
                state: row.get::<_, Option<i64>>(0)?.map(Availability::numbered),
                mainland: row.get(1)?,
                pending: pending.map(Availability::numbered).zip(row.get(3)?),
                found_at: row.get(4)?,
            })
        })
        .optional()?;
    let Some(mut row) = row else {
        return Ok(false);
    };
    let now = song.map_or(Some(Availability::Missing), |song| observed(song, by));
    let is_over = match now {
        // The file hides whether the song itself can be played.
        Some(Availability::Playable) if song.is_some_and(|song| song.in_cloud) => row.restart(),
        Some(now) => {
            let is_bought = song.is_some_and(|song| song.access.tag == Some(Tag::Paid));
            row.take(now, is_bought, by.mainland, at)
        }
        None => {
            row.pending = None;
            false
        }
    };
    let (pending, since) = row.pending.unzip();
    let artists = song.map(|song| {
        let names: Vec<&str> = song.artists.iter().map(|artist| &*artist.name).collect();
        names.join(" / ")
    });
    file.prepare_cached(
        "UPDATE availability SET state = ?, mainland = ?, checked_at = ?, pending = ?,
         pending_since = ?, found_at = ?, title = coalesce(?, title),
         artists = coalesce(?, artists), duration = coalesce(?, duration)
         WHERE owner = ? AND song = ?",
    )?
    .execute(params![
        row.state.map(Availability::number),
        row.mainland,
        at,
        pending.map(Availability::number),
        since,
        row.found_at,
        song.map(|song| &song.title),
        artists,
        song.map(|song| millis(song.duration)),
        owner,
        id.0 as i64,
    ])?;
    Ok(is_over)
}

/// Turns the pending changes that the answer from `at` has confirmed into real
/// ones, unless they are a mass change. Returns whether there are any.
fn confirm(file: &Connection, owner: i64, mainland: bool, at: i64) -> rusqlite::Result<bool> {
    let (changed, since): (i64, Option<i64>) = file
        .prepare_cached(
            "SELECT count(DISTINCT artists), min(pending_since) FROM availability
             WHERE owner = ? AND pending IS NOT NULL",
        )?
        .query_row([owner], |row| Ok((row.get(0)?, row.get(1)?)))?;
    let Some(since) = since else {
        return Ok(false);
    };
    // Songs that were checked shortly before the first change belong to the same
    // pass.
    let compared: i64 = file
        .prepare_cached(
            "SELECT count(DISTINCT artists) FROM availability
             WHERE owner = ? AND state IS NOT NULL AND checked_at >= ?",
        )?
        .query_row([owner, since - DAY], |row| row.get(0))?;
    let changed = if is_mass_change(changed, compared) {
        file.prepare_cached(
            "UPDATE availability SET state = pending, found_at = NULL,
             pending = NULL, pending_since = NULL
             WHERE owner = ?1 AND checked_at = ?2 AND pending_since <= ?2 - ?3",
        )?
        .execute([owner, at, NORMAL])?
    } else {
        let lasts = if mainland {
            CONFIRMED
        } else {
            CONFIRMED_ANYWHERE
        };
        file.prepare_cached(
            "UPDATE availability SET state = pending, found_at = pending_since,
             pending = NULL, pending_since = NULL
             WHERE owner = ?1 AND checked_at = ?2 AND pending_since <= ?2 - ?3",
        )?
        .execute([owner, at, lasts])?
    };
    Ok(changed > 0)
}
