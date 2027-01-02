//! The account's library and play history.

mod changes;
mod covers;
mod recent;
mod saved;
mod tags;

use std::{collections::HashSet, sync::Arc};

use bytes::Bytes;
use lapis_model::{
    AlbumId, AlbumSummary, Answer, ArtistId, ArtistSummary, Artwork, Cursor, Episode, Error,
    ErrorKind, Library, NewPlaylist, Page, Played, PlaylistEdit, PlaylistId, PlaylistKind,
    PlaylistSummary, PodcastSummary, Result, Song, SongId, SongMemory, SongTagGroup, TagGroup,
    TrackEntry, UserId,
};
use serde::Deserialize;

use crate::{
    Api,
    client::Client,
    known::Lists,
    params::Params,
    records::{
        json::{List, loose},
        playlists::{PlaylistRecord, TrackId},
    },
    transport::Request,
};

impl Library for Api {
    fn my_playlists(&self) -> Answer<Vec<PlaylistSummary>> {
        self.run(async |client: Arc<Client>| client.my_playlists().await)
    }

    fn liked_songs(&self) -> Answer<Vec<SongId>> {
        self.run(Client::liked_songs)
    }

    fn set_liked(&self, song: SongId, liked: bool) -> Answer<()> {
        self.carry_out(move |client| client.set_liked(song, liked))
    }

    fn song_memory(&self, song: SongId) -> Answer<Option<SongMemory>> {
        self.run(move |client| client.song_memory(song))
    }

    fn create_playlist(&self, playlist: NewPlaylist) -> Answer<PlaylistSummary> {
        self.carry_out(|client| client.create_playlist(playlist))
    }

    fn edit_playlist(&self, id: PlaylistId, edit: PlaylistEdit) -> Answer<()> {
        self.carry_out(move |client| client.edit_playlist(id, edit))
    }

    fn delete_playlist(&self, id: PlaylistId) -> Answer<()> {
        self.carry_out(move |client| client.delete_playlist(id))
    }

    fn playlist_tags(&self) -> Answer<Vec<TagGroup>> {
        self.run(Client::playlist_tags)
    }

    fn add_to_playlist(&self, id: PlaylistId, songs: Vec<SongId>) -> Answer<()> {
        self.carry_out(move |client| client.add_to_playlist(id, songs))
    }

    fn remove_from_playlist(&self, id: PlaylistId, songs: Vec<SongId>) -> Answer<()> {
        self.carry_out(move |client| client.remove_from_playlist(id, songs))
    }

    fn order_playlist(&self, id: PlaylistId, songs: Vec<SongId>) -> Answer<()> {
        self.carry_out(move |client| client.order_playlist(id, songs))
    }

    fn set_playlist_subscribed(&self, id: PlaylistId, subscribed: bool) -> Answer<()> {
        self.carry_out(move |client| client.set_playlist_subscribed(id, subscribed))
    }

    fn set_playlist_cover(&self, id: PlaylistId, picture: Bytes) -> Answer<Artwork> {
        self.carry_out(move |client| client.set_playlist_cover(id, picture))
    }

    fn publish_playlist(&self, id: PlaylistId) -> Answer<()> {
        self.carry_out(move |client| client.publish_playlist(id))
    }

    fn saved_albums(&self, from: Option<Cursor>) -> Answer<Page<AlbumSummary>> {
        self.run(|client| client.saved_albums(from))
    }

    fn set_album_saved(&self, id: AlbumId, saved: bool) -> Answer<()> {
        self.carry_out(move |client| client.set_album_saved(id, saved))
    }

    fn followed_artists(&self, from: Option<Cursor>) -> Answer<Page<ArtistSummary>> {
        self.run(|client| client.followed_artists(from))
    }

    fn set_artist_followed(&self, id: ArtistId, followed: bool) -> Answer<()> {
        self.carry_out(move |client| client.set_artist_followed(id, followed))
    }

    fn song_tags(&self, entries: Arc<[TrackEntry]>) -> Answer<Vec<SongTagGroup>> {
        self.run(|client| client.song_tags(entries))
    }

    fn recent_songs(&self) -> Answer<Vec<Played<Song>>> {
        self.run(Client::recent_songs)
    }

    fn recent_playlists(&self) -> Answer<Vec<Played<PlaylistSummary>>> {
        self.run(Client::recent_playlists)
    }

    fn recent_albums(&self) -> Answer<Vec<Played<AlbumSummary>>> {
        self.run(Client::recent_albums)
    }

    fn recent_podcasts(&self) -> Answer<Vec<Played<PodcastSummary>>> {
        self.run(Client::recent_podcasts)
    }

    fn recent_episodes(&self) -> Answer<Vec<Played<Episode>>> {
        self.run(Client::recent_episodes)
    }
}

const LISTS_PER_PAGE: usize = 1000;

/// Returns a playlist with the IDs of its songs.
const ENTRIES: &str = "/api/v6/playlist/detail";

#[derive(Deserialize)]
struct PlaylistsReply {
    #[serde(default, deserialize_with = "loose")]
    more: bool,
    #[serde(default)]
    playlist: List<PlaylistRecord>,
}

#[derive(Deserialize)]
struct EntriesReply {
    playlist: PlaylistRecord,
}

impl Client {
    async fn my_playlists(self: &Arc<Self>) -> Result<Vec<PlaylistSummary>> {
        let _turn = self.listing.lock().await;
        self.ask_for_lists().await.map(|(playlists, _)| playlists)
    }

    /// Returns the kinds of the account's playlists. They are loaded only once,
    /// even with concurrent callers.
    async fn lists(self: &Arc<Self>) -> Result<Arc<Lists>> {
        self.signed_in()?;
        let known = || self.state().known().lists.clone();
        if let Some(lists) = known() {
            return Ok(lists);
        }
        let _turn = self.listing.lock().await;
        match known() {
            Some(lists) => Ok(lists),
            None => self.ask_for_lists().await.map(|(_, lists)| lists),
        }
    }

    /// The caller must hold `listing`.
    async fn ask_for_lists(self: &Arc<Self>) -> Result<(Vec<PlaylistSummary>, Arc<Lists>)> {
        let (account, epoch) = self.signed_in()?;
        let user = account.user.id;
        let mut lists: Vec<PlaylistSummary> = self
            .playlists_of(user)
            .await?
            .into_iter()
            .map(|list| {
                let kind = list.kind_in_list_of(user);
                list.into_summary(kind)
            })
            .collect();
        // Stable, so that playlists of the same kind keep the user's order.
        lists.sort_by_key(|list| match list.kind {
            PlaylistKind::Liked => 0,
            PlaylistKind::Own => 1,
            PlaylistKind::Subscribed | PlaylistKind::Other => 2,
        });

        let kinds: Arc<Lists> = Arc::new(lists.iter().map(|list| (list.id, list.kind)).collect());
        if let Some(known) = self.state().known_in(epoch) {
            known.lists = Some(kinds.clone());
        }
        Ok((lists, kinds))
    }

    /// Returns the playlists a user created or subscribed to, in the user's
    /// order.
    pub async fn playlists_of(self: &Arc<Self>, user: UserId) -> Result<Vec<PlaylistRecord>> {
        let mut lists = Vec::new();
        let mut seen = HashSet::new();
        for page in 0.. {
            let request = Request::new(
                "/api/user/playlist",
                Params::default()
                    .with("uid", user.to_string())
                    .with("offset", page * LISTS_PER_PAGE)
                    .with("limit", LISTS_PER_PAGE),
            );
            let reply: PlaylistsReply = self.ask(&request).await?;
            let mut records = reply.playlist.usable(request.label())?;
            records.retain(|list| seen.insert(list.id));
            // If a page contains nothing new, the next ones would not either.
            let done = !reply.more || records.is_empty();
            lists.append(&mut records);
            if done {
                break;
            }
        }
        Ok(lists)
    }

    /// Returns the kind of a playlist for the account. The account's own
    /// playlists have a separate endpoint, so the kind must be known before
    /// requesting one.
    pub async fn kind_of(self: &Arc<Self>, id: PlaylistId) -> Result<PlaylistKind> {
        if self.state().account().is_none() {
            return Ok(PlaylistKind::Other);
        }
        let lists = self.lists().await?;
        Ok(lists.kind(id).unwrap_or(PlaylistKind::Other))
    }

    /// Returns the playlist of liked songs. Without one, no songs are liked.
    pub async fn liked_list(self: &Arc<Self>) -> Result<Option<PlaylistId>> {
        Ok(self.lists().await?.liked())
    }

    pub async fn liked_songs(self: Arc<Self>) -> Result<Vec<SongId>> {
        let Some(id) = self.liked_list().await? else {
            return Ok(Vec::new());
        };
        let entries = self.entries(id).await?.usable(ENTRIES)?;
        Ok(entries.iter().map(|entry| SongId(entry.id)).collect())
    }

    /// Returns the songs that are currently in a playlist of the account.
    async fn entries(self: &Arc<Self>, id: PlaylistId) -> Result<List<TrackId>> {
        let request = Request::new(
            ENTRIES,
            Params::default()
                .with("id", id.to_string())
                .with("n", 0)
                .with("newStyle", true),
        );
        let reply: EntriesReply = self.ask(&request).await?;
        reply.playlist.track_ids.ok_or_else(|| {
            let detail = format!("{}: no songs in the answer", request.label());
            Error::new(ErrorKind::Protocol, detail)
        })
    }
}
