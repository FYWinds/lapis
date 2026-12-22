//! What answers have taught, kept to spare questions.

use std::{collections::HashMap, sync::Arc};

use lapis_model::{EpisodeId, PlaylistId, PlaylistKind, Quality, SongId};
use serde::{Deserialize, Serialize};

use crate::records::access::Privilege;

/// About whoever is signed in. Goes with them.
#[derive(Default)]
pub struct Known {
    pub lists: Option<Arc<Lists>>,
    /// The account was already given songs to roam through.
    pub roamed: bool,
}

/// The account's own lists and what they are to it.
#[derive(Clone)]
pub struct Lists(HashMap<PlaylistId, PlaylistKind>);

impl FromIterator<(PlaylistId, PlaylistKind)> for Lists {
    fn from_iter<I: IntoIterator<Item = (PlaylistId, PlaylistKind)>>(lists: I) -> Self {
        Self(lists.into_iter().collect())
    }
}

impl Lists {
    pub fn kind(&self, id: PlaylistId) -> Option<PlaylistKind> {
        self.0.get(&id).copied()
    }

    /// The playlist the liked songs are in, which not every account has.
    pub fn liked(&self) -> Option<PlaylistId> {
        let mut lists = self.0.iter();
        lists
            .find(|(_, kind)| **kind == PlaylistKind::Liked)
            .map(|(id, _)| *id)
    }

    /// `None` when the account no longer has it.
    pub fn note(&mut self, id: PlaylistId, kind: Option<PlaylistKind>) {
        match kind {
            Some(kind) => self.0.insert(id, kind),
            None => self.0.remove(&id),
        };
    }
}

/// About what the service has. The same whoever is signed in.
#[derive(Default)]
pub struct Catalogue {
    pub songs: HashMap<SongId, KnownSong>,
    /// The number the sound of an episode has among the songs.
    pub sounds: HashMap<EpisodeId, SongId>,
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

impl Catalogue {
    pub fn note<'a>(&mut self, privileges: impl IntoIterator<Item = &'a Privilege>) {
        for privilege in privileges {
            let song = self.songs.entry(SongId(privilege.id)).or_default();
            song.flags = Some(privilege.flag);
            song.terms.get_or_insert_default().fee = privilege.fee;
        }
    }
}
