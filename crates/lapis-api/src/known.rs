//! Data from earlier answers, cached to avoid requests.

use std::{collections::HashMap, sync::Arc};

use lapis_model::{EpisodeId, PlaylistId, PlaylistKind, Quality, SongId};
use serde::{Deserialize, Serialize};

use crate::records::access::Privilege;

/// Data about the signed-in user. Cleared when they sign out.
#[derive(Default)]
pub struct Known {
    pub lists: Option<Arc<Lists>>,
    /// Whether the account has already received songs for roaming.
    pub roamed: bool,
}

/// The account's playlists and their kinds.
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

    /// Returns the playlist of liked songs, which not every account has.
    pub fn liked(&self) -> Option<PlaylistId> {
        let mut lists = self.0.iter();
        lists
            .find(|(_, kind)| **kind == PlaylistKind::Liked)
            .map(|(id, _)| *id)
    }

    /// `kind` is `None` if the account no longer has the playlist.
    pub fn note(&mut self, id: PlaylistId, kind: Option<PlaylistKind>) {
        match kind {
            Some(kind) => self.0.insert(id, kind),
            None => self.0.remove(&id),
        };
    }
}

/// Data about the service's catalog, which does not depend on the account.
#[derive(Default)]
pub struct Catalogue {
    pub songs: HashMap<SongId, KnownSong>,
    /// The song ID of an episode's audio.
    pub sounds: HashMap<EpisodeId, SongId>,
}

#[derive(Clone, Copy, Default)]
pub struct KnownSong {
    /// The service's bit set for the song, which includes the available
    /// qualities.
    pub flags: Option<i64>,
    pub terms: Option<Terms>,
    /// The requested quality, if it was higher than the one received.
    pub asked: Option<Quality>,
}

/// Values that playback reports repeat for a song, as sent by the service.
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
