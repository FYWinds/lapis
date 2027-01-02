//! Looks up songs, albums, artists and playlists by ID.

mod identify;
pub mod lyrics;
mod pages;
mod wiki;

use std::{collections::HashMap, sync::Arc, time::Duration};

use lapis_model::{
    Album, AlbumId, AlbumSummary, Answer, Artist, ArtistId, Catalog, Cursor, Error, ErrorKind,
    FileTags, Lyrics, Page, Playlist, PlaylistId, PlaylistKind, Result, Scene, Song, SongId,
    SongWiki,
};
use serde::Deserialize;

use crate::{
    Api, batches,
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

    fn choruses(&self, ids: Vec<SongId>) -> Answer<HashMap<SongId, Duration>> {
        self.run(|client| client.choruses(ids))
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

    fn song_wiki(&self, song: SongId) -> Answer<SongWiki> {
        self.run(move |client| client.song_wiki(song))
    }

    fn lyric_text(&self, song: SongId) -> Answer<Option<Arc<str>>> {
        self.run(move |client| client.lyric_text(song))
    }

    fn identify(&self, files: Vec<FileTags>) -> Answer<Vec<Option<Song>>> {
        self.run(|client| client.identify(files))
    }
}

/// The service rejects requests for many more songs than this.
const SONGS_PER_REQUEST: usize = 500;
const SONG_REQUESTS_AT_ONCE: usize = 4;

#[derive(Deserialize)]
struct PlaylistReply {
    playlist: PlaylistRecord,
}

#[derive(Deserialize)]
pub struct SongsReply {
    #[serde(default)]
    pub songs: List<SongRecord>,
    #[serde(default)]
    pub privileges: List<Privilege>,
}

const SONGS: &str = "/api/v3/song/detail";

const CHORUSES: &str = "/api/song/chorus";

#[derive(Deserialize)]
struct ChorusesReply {
    #[serde(default)]
    chorus: List<ChorusRecord>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChorusRecord {
    id: u64,
    /// In milliseconds.
    start_time: u64,
}

/// Privileges of songs that were sent without them.
#[derive(Default, Deserialize)]
struct PrivilegesReply {
    #[serde(default)]
    data: List<Privilege>,
}

impl Client {
    async fn playlist(self: Arc<Self>, id: PlaylistId) -> Result<Playlist> {
        let kind = self.kind_of(id).await?;
        let answer = self.playlist_as(id, kind).await?;
        let mine = {
            let state = self.state();
            let user = state.account().map(|account| account.user.id);
            user.filter(|user| answer.1.playlist.user_id == Some(user.0))
                .map(|user| (user, state.epoch()))
        };
        let (kind, (label, reply)) = match mine {
            // Created elsewhere after the account's playlists were loaded.
            Some((user, epoch)) if kind == PlaylistKind::Other => {
                let kind = answer.1.playlist.kind_in_list_of(user);
                self.note_list(epoch, id, Some(kind));
                (kind, self.playlist_as(id, kind).await?)
            }
            _ => (kind, answer),
        };

        let mut playlist = reply.playlist;
        let own = matches!(kind, PlaylistKind::Liked | PlaylistKind::Own);
        if own && !playlist.is_whole() {
            let detail = "a playlist of the account cannot be read completely";
            return Err(Error::new(ErrorKind::Protocol, detail));
        }
        let entries = playlist.track_ids.take().unwrap_or_default();
        // An incomplete list would be mistaken for the whole playlist.
        let entries = entries.complete(label)?;
        Ok(playlist.into_playlist(kind, entries))
    }

    /// Returns the label of the endpoint, for the log, and its answer. The
    /// answer contains the IDs of all songs but no details: most songs are
    /// already known, and the details would be by far the largest part.
    async fn playlist_as(
        self: &Arc<Self>,
        id: PlaylistId,
        kind: PlaylistKind,
    ) -> Result<(&'static str, PlaylistReply)> {
        let own = matches!(kind, PlaylistKind::Liked | PlaylistKind::Own);
        let request = if own {
            let params = Params::default()
                .with("id", id.to_string())
                .with("n", 0)
                .with("newStyle", true);
            Request::new("/api/v6/playlist/detail", params)
        } else {
            let params = Params::default()
                .with("id", id.to_string())
                .with("n", 0)
                .with("s", 0);
            Request::new("/api/playlist/v4/detail", params)
        };
        Ok((request.label(), self.ask(&request).await?))
    }

    /// Loads the records of songs, and what the account may do with them.
    pub async fn song_records(self: &Arc<Self>, ids: &[SongId]) -> Result<SongsReply> {
        let list: Vec<String> = ids
            .iter()
            .map(|id| format!(r#"{{"id":"{id}","v":0}}"#))
            .collect();
        let request = Request::new(
            SONGS,
            Params::default()
                .with("c", format!("[{}]", list.join(",")))
                .with("trialMode", scene_number(Scene::Elsewhere)),
        );
        self.ask(&request).await
    }

    /// Loads only what the account may do with songs.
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
        let wanted = batches::distinct(&ids);
        let requests = wanted.chunks(SONGS_PER_REQUEST);
        let requests = requests.map(|batch| self.song_batch(batch)).collect();
        batches::collect(&ids, requests, SONG_REQUESTS_AT_ONCE, SONGS, |song| song.id).await
    }

    async fn choruses(self: Arc<Self>, ids: Vec<SongId>) -> Result<HashMap<SongId, Duration>> {
        let wanted = batches::distinct(&ids);
        let mut choruses = HashMap::new();
        for ids in wanted.chunks(SONGS_PER_REQUEST) {
            let request = Request::new(CHORUSES, Params::default().with("ids", id_list(ids)));
            let reply: ChorusesReply = self.ask(&request).await?;
            let found = reply.chorus.usable(CHORUSES)?.into_iter();
            choruses.extend(found.map(|it| (SongId(it.id), Duration::from_millis(it.start_time))));
        }
        Ok(choruses)
    }

    /// Returns the songs, and how many could not be read.
    async fn song_batch(self: &Arc<Self>, ids: &[SongId]) -> Result<(Vec<Song>, usize)> {
        let reply = self.song_records(ids).await?;
        let (songs, skipped) = reply.songs.readable(SONGS);
        Ok((self.songs_from(songs, reply.privileges), skipped))
    }
}
