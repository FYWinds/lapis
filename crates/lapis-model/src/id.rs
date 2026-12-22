use std::{fmt, sync::Arc};

use serde::{Deserialize, Serialize};

macro_rules! ids {
    ($($(#[$doc:meta])* $name:ident),* $(,)?) => {$(
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub u64);

        impl $name {
            /// For sources that write zero when there is none.
            pub fn nonzero(number: u64) -> Option<Self> {
                (number != 0).then_some(Self(number))
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }
    )*};
}

ids! {
    /// Zero for a song the catalogue does not have (an unmatched file on this
    /// machine). Then only the file tells it from others.
    SongId,
    AlbumId,
    ArtistId,
    PlaylistId,
    UserId,
    PodcastId,
    /// One episode of a podcast.
    EpisodeId,
    /// A song in the music library of this machine, or a part of a file that
    /// holds several. Nobody else knows it.
    FileId,
    /// A folder of that library.
    FolderId,
    CommentId,
}

/// Of a podcast category, or of one of the parts it is divided into. Not a
/// number, though it is made of digits: some begin with zeros, and the service
/// does not know them without.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PodcastCategoryId(pub Arc<str>);

impl fmt::Display for PodcastCategoryId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
