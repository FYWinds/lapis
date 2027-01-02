use std::sync::Arc;

use bytes::Bytes;

use serde::{Deserialize, Serialize};

use crate::{
    AlbumId, AlbumSummary, Answer, ArtistId, ArtistSummary, Artwork, Cursor, DeviceKind, Episode,
    Page, PlaylistId, PlaylistSummary, PodcastSummary, Song, SongId, SongMemory, TrackEntry,
};

/// The account's collection and play history.
pub trait Library: Send + Sync + 'static {
    /// The account's own playlists, starting with the liked songs, followed by
    /// the ones it subscribed to.
    fn my_playlists(&self) -> Answer<Vec<PlaylistSummary>>;

    /// Every song the account likes, newest first. Used for the heart icons and
    /// to pick a seed for heartbeat mode.
    fn liked_songs(&self) -> Answer<Vec<SongId>>;

    fn set_liked(&self, song: SongId, liked: bool) -> Answer<()>;

    /// `None` if the account has never played the song.
    fn song_memory(&self, song: SongId) -> Answer<Option<SongMemory>>;

    fn create_playlist(&self, playlist: NewPlaylist) -> Answer<PlaylistSummary>;

    /// Each field is updated with a separate request, so a failure can leave
    /// some of them changed.
    fn edit_playlist(&self, id: PlaylistId, edit: PlaylistEdit) -> Answer<()>;

    fn delete_playlist(&self, id: PlaylistId) -> Answer<()>;

    /// The tags available for playlists, in groups.
    fn playlist_tags(&self) -> Answer<Vec<TagGroup>>;

    /// Inserts the songs at the top of the playlist in the given order, so the
    /// first one becomes the first song of the playlist. When adding many songs
    /// in several calls, start with the last batch. Fails with
    /// [`Duplicate`](crate::ErrorKind::Duplicate) if the playlist already
    /// contains the songs.
    fn add_to_playlist(&self, id: PlaylistId, songs: Vec<SongId>) -> Answer<()>;

    fn remove_from_playlist(&self, id: PlaylistId, songs: Vec<SongId>) -> Answer<()>;

    /// `songs` is the whole playlist in its new order, not only the moved songs.
    fn order_playlist(&self, id: PlaylistId, songs: Vec<SongId>) -> Answer<()>;

    /// Only for playlists of other users.
    fn set_playlist_subscribed(&self, id: PlaylistId, subscribed: bool) -> Answer<()>;

    /// `picture` is a square JPEG. Returns the new cover as it is publicly
    /// visible.
    fn set_playlist_cover(&self, id: PlaylistId, picture: Bytes) -> Answer<Artwork>;

    /// Makes a private playlist public. This cannot be undone.
    fn publish_playlist(&self, id: PlaylistId) -> Answer<()>;

    /// The albums in the account's collection.
    fn saved_albums(&self, from: Option<Cursor>) -> Answer<Page<AlbumSummary>>;

    fn set_album_saved(&self, id: AlbumId, saved: bool) -> Answer<()>;

    /// The followed artists. Followed users who are not artists are excluded.
    fn followed_artists(&self, from: Option<Cursor>) -> Answer<Page<ArtistSummary>>;

    fn set_artist_followed(&self, id: ArtistId, followed: bool) -> Answer<()>;

    /// The tags for filtering the songs of a playlist. `entries` must contain
    /// all of its entries.
    fn song_tags(&self, entries: Arc<[TrackEntry]>) -> Answer<Vec<SongTagGroup>>;

    /// Recently played songs from all devices, latest first.
    fn recent_songs(&self) -> Answer<Vec<Played<Song>>>;
    fn recent_playlists(&self) -> Answer<Vec<Played<PlaylistSummary>>>;
    fn recent_albums(&self) -> Answer<Vec<Played<AlbumSummary>>>;
    fn recent_podcasts(&self) -> Answer<Vec<Played<PodcastSummary>>>;
    fn recent_episodes(&self) -> Answer<Vec<Played<Episode>>>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewPlaylist {
    pub title: Arc<str>,
    /// A private playlist can be made public later, but not the other way
    /// around.
    pub private: bool,
}

/// Changes to a playlist. Fields that are `None` stay unchanged.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlaylistEdit {
    pub title: Option<Arc<str>>,
    /// An empty string removes the description.
    pub description: Option<Arc<str>>,
    pub tags: Option<Vec<Arc<str>>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagGroup {
    pub name: Arc<str>,
    pub tags: Vec<Arc<str>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SongTagGroup {
    pub name: Arc<str>,
    pub tags: Vec<SongTag>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SongTag {
    pub name: Arc<str>,
    pub songs: Vec<SongId>,
}

/// An item together with the time it was last played.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Played<T> {
    pub item: T,
    pub at: i64,
    /// `None` if the service does not provide it.
    pub device: Option<DeviceKind>,
}
