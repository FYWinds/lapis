//! What answers have taught, kept to spare questions. It is about whoever is
//! signed in, and goes with them.

use std::collections::HashMap;

use lapis_model::{EpisodeId, PlaylistId, PlaylistKind, Quality, SongId};
use serde::{Deserialize, Serialize};

use crate::records::access::Privilege;

#[derive(Default)]
pub struct Known {
    /// The account's own lists and what they are to it.
    pub lists: Option<HashMap<PlaylistId, PlaylistKind>>,
    pub songs: HashMap<SongId, KnownSong>,
    /// The number the sound of an episode has among the songs.
    pub sounds: HashMap<EpisodeId, SongId>,
    /// The account was already given songs to roam through.
    pub roamed: bool,
}

#[derive(Clone, Copy, Default)]
pub struct KnownSong {
    /// What the catalogue has of it, as the service's bit set.
    pub flags: Option<i64>,
    pub terms: Option<Terms>,
    /// What it was asked for in, when that is more than what came.
    pub asked: Option<Quality>,
}

/// What reports repeat about a song, as the service sent it.
#[derive(Clone, Copy, Default, Serialize, Deserialize)]
pub struct Terms {
    pub fee: i64,
    pub right_source: i64,
}

impl Known {
    /// The playlist the liked songs are in, which not every account has. `None`
    /// while its lists are not known.
    pub fn liked_list(&self) -> Option<Option<PlaylistId>> {
        let lists = self.lists.as_ref()?;
        Some(
            lists
                .iter()
                .find(|(_, kind)| **kind == PlaylistKind::Liked)
                .map(|(id, _)| *id),
        )
    }

    pub fn note<'a>(&mut self, privileges: impl IntoIterator<Item = &'a Privilege>) {
        for privilege in privileges {
            let song = self.songs.entry(SongId(privilege.id)).or_default();
            song.flags = Some(privilege.flag);
            song.terms.get_or_insert_default().fee = privilege.fee;
        }
    }
}
