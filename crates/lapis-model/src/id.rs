use std::{fmt, sync::Arc};

use serde::{Deserialize, Serialize};

macro_rules! ids {
    ($($(#[$doc:meta])* $name:ident),* $(,)?) => {$(
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub u64);

        impl $name {
            /// For sources that use zero to mean "none".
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
    /// Zero for a song that is not in the catalog (an unmatched local file).
    /// Such songs can only be told apart by their file.
    SongId,
    AlbumId,
    ArtistId,
    PlaylistId,
    UserId,
    PodcastId,
    /// One episode of a podcast.
    EpisodeId,
    /// A song in the local music library, or one track of a file that contains
    /// several. Only valid on this machine.
    FileId,
    /// A folder in the local music library.
    FolderId,
    CommentId,
    /// A private message.
    MessageId,
}

/// The ID of a podcast category or subcategory. It consists of digits but is
/// not a number: some IDs have leading zeros, and the service does not recognize
/// them without.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PodcastCategoryId(pub Arc<str>);

impl fmt::Display for PodcastCategoryId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
