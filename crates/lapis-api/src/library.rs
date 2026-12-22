//! What the account collected and what it played.

use std::{collections::HashSet, sync::Arc};

use lapis_model::{
    AlbumSummary, Answer, Episode, Library, NewPlaylist, Played, PlaylistEdit, PlaylistId,
    PlaylistKind, PlaylistSummary, PodcastSummary, Result, Song, SongId, SongTagGroup, TagGroup,
    TrackEntry, UserId,
};
use serde::Deserialize;

use crate::{
    Api,
    client::Client,
    params::Params,
    records::{
        json::{List, lax},
        playlists::PlaylistRecord,
    },
    transport::Request,
    unfinished::unfinished,
};

impl Library for Api {
    fn my_playlists(&self) -> Answer<Vec<PlaylistSummary>> {
        self.run(async |client: Arc<Client>| client.my_playlists().await)
    }

    fn liked_songs(&self) -> Answer<Vec<SongId>> {
        self.run(Client::liked_songs)
    }

    fn set_liked(&self, _song: SongId, _liked: bool) -> Answer<()> {
        unfinished("set_liked")
    }

    fn create_playlist(&self, _playlist: NewPlaylist) -> Answer<PlaylistSummary> {
        unfinished("create_playlist")
    }

    fn edit_playlist(&self, _id: PlaylistId, _edit: PlaylistEdit) -> Answer<()> {
        unfinished("edit_playlist")
    }

    fn delete_playlist(&self, _id: PlaylistId) -> Answer<()> {
        unfinished("delete_playlist")
    }

    fn playlist_tags(&self) -> Answer<Vec<TagGroup>> {
        unfinished("playlist_tags")
    }

    fn add_to_playlist(&self, _id: PlaylistId, _songs: Vec<SongId>) -> Answer<()> {
        unfinished("add_to_playlist")
    }

    fn remove_from_playlist(&self, _id: PlaylistId, _songs: Vec<SongId>) -> Answer<()> {
        unfinished("remove_from_playlist")
    }

    fn order_playlist(&self, _id: PlaylistId, _songs: Vec<SongId>) -> Answer<()> {
        unfinished("order_playlist")
    }

    fn set_playlist_subscribed(&self, _id: PlaylistId, _subscribed: bool) -> Answer<()> {
        unfinished("set_playlist_subscribed")
    }

    fn song_tags(&self, _entries: Arc<[TrackEntry]>) -> Answer<Vec<SongTagGroup>> {
        unfinished("song_tags")
    }

    fn recent_songs(&self) -> Answer<Vec<Played<Song>>> {
        unfinished("recent_songs")
    }

    fn recent_playlists(&self) -> Answer<Vec<Played<PlaylistSummary>>> {
        unfinished("recent_playlists")
    }

    fn recent_albums(&self) -> Answer<Vec<Played<AlbumSummary>>> {
        unfinished("recent_albums")
    }

    fn recent_podcasts(&self) -> Answer<Vec<Played<PodcastSummary>>> {
        unfinished("recent_podcasts")
    }

    fn recent_episodes(&self) -> Answer<Vec<Played<Episode>>> {
        unfinished("recent_episodes")
    }
}

const LISTS_PER_PAGE: usize = 1000;

#[derive(Deserialize)]
struct PlaylistsReply {
    #[serde(default, deserialize_with = "lax")]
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
        let (user, epoch) = {
            let state = self.state();
            (state.signed_in()?.user.id, state.epoch)
        };
        let mut lists: Vec<PlaylistSummary> = self
            .playlists_of(user)
            .await?
            .into_iter()
            .map(|list| {
                let kind = list.kind_in_list_of(user);
                list.into_summary(kind)
            })
            .collect();
        // Stable: within a kind the order stays the one the user gave them.
        lists.sort_by_key(|list| match list.kind {
            PlaylistKind::Liked => 0,
            PlaylistKind::Own => 1,
            PlaylistKind::Subscribed | PlaylistKind::Other => 2,
        });

        let mut state = self.state();
        if state.epoch == epoch {
            state.lists = Some(lists.iter().map(|list| (list.id, list.kind)).collect());
        }
        Ok(lists)
    }

    /// Those somebody made and those they subscribed to, in their order.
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
            // A page of nothing new would be followed by more of them.
            let done = !reply.more || records.is_empty();
            lists.append(&mut records);
            if done {
                break;
            }
        }
        Ok(lists)
    }

    /// What a playlist is to the account. The two kinds have endpoints of their
    /// own, so the account's lists have to be known before asking for one.
    pub async fn kind_of(self: &Arc<Self>, id: PlaylistId) -> Result<PlaylistKind> {
        let known = {
            let state = self.state();
            match (&state.lists, state.account()) {
                (Some(lists), _) => Some(lists.get(&id).copied()),
                (None, None) => Some(None),
                (None, Some(_)) => None,
            }
        };
        let kind = match known {
            Some(kind) => kind,
            None => self
                .my_playlists()
                .await?
                .iter()
                .find(|list| list.id == id)
                .map(|list| list.kind),
        };
        Ok(kind.unwrap_or(PlaylistKind::Other))
    }

    /// The playlist the liked songs are in; an account without one likes none.
    pub async fn liked_list(self: &Arc<Self>) -> Result<Option<PlaylistId>> {
        let known = {
            let state = self.state();
            state.signed_in()?;
            state.lists.as_ref().map(|lists| {
                lists
                    .iter()
                    .find(|(_, kind)| **kind == PlaylistKind::Liked)
                    .map(|(id, _)| *id)
            })
        };
        if let Some(known) = known {
            return Ok(known);
        }
        let lists = self.my_playlists().await?;
        Ok(lists
            .iter()
            .find(|list| list.kind == PlaylistKind::Liked)
            .map(|list| list.id))
    }

    async fn liked_songs(self: Arc<Self>) -> Result<Vec<SongId>> {
        let Some(id) = self.liked_list().await? else {
            return Ok(Vec::new());
        };
        let request = Request::new(
            "/api/v6/playlist/detail",
            Params::default()
                .with("id", id.to_string())
                .with("n", 0)
                .with("newStyle", true),
        );
        let reply: EntriesReply = self.ask(&request).await?;
        let entries = reply.playlist.track_ids.usable(request.label())?;
        Ok(entries.iter().map(|entry| SongId(entry.id)).collect())
    }
}
