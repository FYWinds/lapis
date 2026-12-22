use std::fmt;

use serde::{Deserialize, Serialize};

macro_rules! ids {
    ($($(#[$doc:meta])* $name:ident),* $(,)?) => {$(
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub u64);

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }
    )*};
}

ids! {
    SongId,
    /// Zero when a song has no album in the catalogue (an unmatched cloud file).
    AlbumId,
    /// Zero for a name the catalogue does not know.
    ArtistId,
    PlaylistId,
    UserId,
    PodcastId,
    /// One episode of a podcast.
    EpisodeId,
    /// Of a podcast category, or of one of the parts it is divided into.
    PodcastCategoryId,
    CommentId,
}
