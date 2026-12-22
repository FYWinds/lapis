//! What the service has, looked up by its number.

mod identify;
pub mod lyrics;
mod pages;

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use futures_util::stream::{self, StreamExt, TryStreamExt};
use lapis_model::{
    Album, AlbumId, AlbumSummary, Answer, Artist, ArtistId, Catalog, Cursor, FileTags, Lyrics,
    Page, Playlist, PlaylistId, PlaylistKind, Result, Scene, Song, SongId,
};
use serde::Deserialize;

use crate::{
    Api,
    client::Client,
    params::{Params, id_list},
    playback::scene_number,
    records::{access::Privilege, json::List, playlists::PlaylistRecord, songs::SongRecord},
    transport::Request,
};

impl Catalog for Api {
    fn playlist(&self, id: PlaylistId) -> Answer<Playlist> {
        self.run(move |client| client.playlist(id))
    }

    fn songs(&self, ids: Vec<SongId>) -> Answer<Vec<Song>> {
        self.run(|client| client.songs(ids))
    }

    fn album(&self, id: AlbumId) -> Answer<Album> {
        self.run(move |client| client.album(id))
    }

    fn artist(&self, id: ArtistId) -> Answer<Artist> {
        self.run(move |client| client.artist(id))
    }

    fn artist_songs(&self, id: ArtistId, from: Option<Cursor>) -> Answer<Page<Song>> {
        self.run(move |client| client.artist_songs(id, from))
    }

    fn artist_albums(&self, id: ArtistId, from: Option<Cursor>) -> Answer<Page<AlbumSummary>> {
        self.run(move |client| client.artist_albums(id, from))
    }

    fn lyrics(&self, song: SongId) -> Answer<Lyrics> {
        self.run(move |client| client.lyrics(song))
    }

    fn lyric_text(&self, song: SongId) -> Answer<Option<Arc<str>>> {
        self.run(move |client| client.lyric_text(song))
    }

    fn identify(&self, files: Vec<FileTags>) -> Answer<Vec<Option<Song>>> {
        self.run(|client| client.identify(files))
    }
}

/// The service turns down much more than this at once.
const SONGS_PER_REQUEST: usize = 500;
const SONG_REQUESTS_AT_ONCE: usize = 4;

#[derive(Deserialize)]
struct PlaylistReply {
    playlist: PlaylistRecord,
    #[serde(default)]
    privileges: List<Privilege>,
}

#[derive(Deserialize)]
struct SongsReply {
    #[serde(default)]
    songs: List<SongRecord>,
    #[serde(default)]
    privileges: List<Privilege>,
}

/// About songs that came without.
#[derive(Default, Deserialize)]
struct PrivilegesReply {
    #[serde(default)]
    data: List<Privilege>,
}

impl Client {
    async fn playlist(self: Arc<Self>, id: PlaylistId) -> Result<Playlist> {
        let kind = self.kind_of(id).await?;
        let own = matches!(kind, PlaylistKind::Liked | PlaylistKind::Own);
        let request = if own {
            let mut params = Params::default()
                .with("id", id.to_string())
                .with("n", SONGS_PER_REQUEST)
                .with("s", 0)
                .with("newStyle", true);
            if kind == PlaylistKind::Liked {
                params = params.with("trialMode", scene_number(Scene::Liked));
            }
            Request::new("/api/v6/playlist/detail", params)
        } else {
            let params = Params::default()
                .with("id", id.to_string())
                .with("n", 0)
                .with("s", 0);
            Request::new("/api/playlist/v4/detail", params)
        };
        let PlaylistReply {
            mut playlist,
            privileges,
        } = self.ask(&request).await?;
        let tracks = std::mem::take(&mut playlist.tracks).usable(request.label())?;
        let entries = std::mem::take(&mut playlist.track_ids).usable(request.label())?;
        let songs = self.songs_from(tracks, privileges);
        Ok(playlist.into_playlist(kind, entries, songs))
    }

    /// The records of songs, and what the account may do with them.
    pub async fn song_records(
        self: &Arc<Self>,
        ids: &[SongId],
    ) -> Result<(Vec<SongRecord>, List<Privilege>)> {
        let list: Vec<String> = ids
            .iter()
            .map(|id| format!(r#"{{"id":"{id}","v":0}}"#))
            .collect();
        let request = Request::new(
            "/api/v3/song/detail",
            Params::default()
                .with("c", format!("[{}]", list.join(",")))
                .with("trialMode", scene_number(Scene::Elsewhere)),
        );
        let reply: SongsReply = self.ask(&request).await?;
        Ok((reply.songs.usable(request.label())?, reply.privileges))
    }

    /// Only what the account may do with them.
    pub async fn privileges(
        self: &Arc<Self>,
        ids: impl IntoIterator<Item = u64>,
    ) -> Result<List<Privilege>> {
        let request = Request::new(
            "/api/song/enhance/privilege",
            Params::default().with("ids", id_list(ids)),
        );
        Ok(self.ask::<PrivilegesReply>(&request).await?.data)
    }

    pub async fn songs(self: Arc<Self>, ids: Vec<SongId>) -> Result<Vec<Song>> {
        let mut seen = HashSet::with_capacity(ids.len());
        let wanted: Vec<SongId> = ids.iter().copied().filter(|id| seen.insert(*id)).collect();
        // Made ahead of the stream: a closure inside it that borrows its input
        // keeps the compiler from seeing that the whole can change threads.
        let batches: Vec<_> = wanted
            .chunks(SONGS_PER_REQUEST)
            .map(|batch| self.song_batch(batch))
            .collect();
        let found: Vec<Vec<Song>> = stream::iter(batches)
            .buffered(SONG_REQUESTS_AT_ONCE)
            .try_collect()
            .await?;
        let found: HashMap<SongId, Song> = found
            .into_iter()
            .flatten()
            .map(|song| (song.id, song))
            .collect();
        Ok(ids
            .into_iter()
            .filter_map(|id| found.get(&id).cloned())
            .collect())
    }

    async fn song_batch(self: &Arc<Self>, ids: &[SongId]) -> Result<Vec<Song>> {
        let (songs, privileges) = self.song_records(ids).await?;
        Ok(self.songs_from(songs, privileges))
    }
}
