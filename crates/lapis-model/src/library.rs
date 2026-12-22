use std::sync::Arc;

use bytes::Bytes;

use serde::{Deserialize, Serialize};

use crate::{
    AlbumId, AlbumSummary, Answer, ArtistId, ArtistSummary, Artwork, Cursor, DeviceKind, Episode,
    Page, PlaylistId, PlaylistSummary, PodcastSummary, Song, SongId, TrackEntry,
};

/// What the account collected and what it played.
pub trait Library: Send + Sync + 'static {
    /// The account's own playlists, the liked songs first, then the ones it
    /// subscribed to.
    fn my_playlists(&self) -> Answer<Vec<PlaylistSummary>>;

    /// Every song the account likes, the latest first. For the hearts, and for
    /// the heartbeat mode to choose from.
    fn liked_songs(&self) -> Answer<Vec<SongId>>;

    fn set_liked(&self, song: SongId, liked: bool) -> Answer<()>;

    fn create_playlist(&self, playlist: NewPlaylist) -> Answer<PlaylistSummary>;

    /// The service takes the parts one by one, so a failure can leave some of
    /// them changed.
    fn edit_playlist(&self, id: PlaylistId, edit: PlaylistEdit) -> Answer<()>;

    fn delete_playlist(&self, id: PlaylistId) -> Answer<()>;

    /// What a playlist can be tagged with, in groups.
    fn playlist_tags(&self) -> Answer<Vec<TagGroup>>;

    /// They go to the beginning of the playlist, in the order given here: the
    /// first one becomes its first song. Whoever adds many in several calls has
    /// to begin with the last ones. Fails with
    /// [`Duplicate`](crate::ErrorKind::Duplicate) for songs that are in it.
    fn add_to_playlist(&self, id: PlaylistId, songs: Vec<SongId>) -> Answer<()>;

    fn remove_from_playlist(&self, id: PlaylistId, songs: Vec<SongId>) -> Answer<()>;

    /// `songs` is the whole playlist in its new order, not only what moved.
    fn order_playlist(&self, id: PlaylistId, songs: Vec<SongId>) -> Answer<()>;

    /// For other people's playlists.
    fn set_playlist_subscribed(&self, id: PlaylistId, subscribed: bool) -> Answer<()>;

    /// `picture` is a square JPEG. The answer is the new cover as everybody
    /// sees it.
    fn set_playlist_cover(&self, id: PlaylistId, picture: Bytes) -> Answer<Artwork>;

    /// Lets everybody see a private playlist. There is no way back.
    fn publish_playlist(&self, id: PlaylistId) -> Answer<()>;

    /// The albums in the collection.
    fn saved_albums(&self, from: Option<Cursor>) -> Answer<Page<AlbumSummary>>;

    fn set_album_saved(&self, id: AlbumId, saved: bool) -> Answer<()>;

    /// Without the people the account follows who are no artists.
    fn followed_artists(&self, from: Option<Cursor>) -> Answer<Page<ArtistSummary>>;

    fn set_artist_followed(&self, id: ArtistId, followed: bool) -> Answer<()>;

    /// By which tags the songs of a playlist can be narrowed down. `entries`
    /// are all of its entries.
    fn song_tags(&self, entries: Arc<[TrackEntry]>) -> Answer<Vec<SongTagGroup>>;

    /// What the account played lately on any device, the latest first.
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
    /// round.
    pub private: bool,
}

/// What to change about a playlist; what is missing stays as it is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlaylistEdit {
    pub title: Option<Arc<str>>,
    /// Empty for none.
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

/// Something that was played, and when that was last.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Played<T> {
    pub item: T,
    pub at: i64,
    /// Missing where the service does not tell.
    pub device: Option<DeviceKind>,
}
