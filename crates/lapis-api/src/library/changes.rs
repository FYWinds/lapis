//! What the account does to its songs and playlists.

use std::{collections::HashMap, sync::Arc};

use lapis_model::{
    Artwork, Error, ErrorKind, NewPlaylist, PlaylistEdit, PlaylistId, PlaylistKind,
    PlaylistSummary, Result, SongId,
};
use serde::Deserialize;
use serde_json::{Value, value::RawValue};

use crate::{
    client::Client,
    params::{Params, id_list},
    records::{
        json::{Head, loose},
        playlists::PlaylistRecord,
    },
    refusal,
    transport::Request,
};

const PUBLIC: i64 = 0;
const PRIVATE: i64 = 10;

const PHONE_NEEDED: i64 = 521;
const IN_IT_ALREADY: i64 = 502;

#[derive(Deserialize)]
struct NewPlaylistReply {
    id: u64,
    #[serde(default, deserialize_with = "loose")]
    playlist: Option<PlaylistRecord>,
}

impl Client {
    pub(super) async fn set_liked(self: Arc<Self>, song: SongId, liked: bool) -> Result<()> {
        let user = self.state().signed_in()?.user.id;
        let request = Request::new(
            "/api/song/like",
            Params::default()
                .with("trackId", song.to_string())
                .with("userid", user.to_string())
                .with("like", liked),
        );
        self.change(request, &[]).await.map(drop)
    }

    pub(super) async fn create_playlist(
        self: Arc<Self>,
        playlist: NewPlaylist,
    ) -> Result<PlaylistSummary> {
        let (user, epoch) = {
            let state = self.state();
            (state.signed_in()?.user.clone(), state.epoch)
        };
        let request = Request::new(
            "/api/playlist/create",
            Params::default()
                .with("uid", user.id.to_string())
                .with("name", &*playlist.title)
                .with("privacy", if playlist.private { PRIVATE } else { PUBLIC }),
        );
        let reply = self
            .change(request, &[(PHONE_NEEDED, ErrorKind::PhoneNeeded)])
            .await?;
        let NewPlaylistReply { id, playlist: made } = reply.read()?;
        let id = PlaylistId(id);
        self.note_list(epoch, id, Some(PlaylistKind::Own));
        Ok(match made {
            Some(made) => made.into_summary(PlaylistKind::Own),
            // It is there all the same: an error would have it made twice.
            None => PlaylistSummary {
                id,
                title: playlist.title,
                artwork: Artwork::None,
                owner: Some(user),
                kind: PlaylistKind::Own,
                private: playlist.private,
                song_count: 0,
                songs_changed_at: None,
                play_count: 0,
            },
        })
    }

    pub(super) async fn edit_playlist(
        self: Arc<Self>,
        id: PlaylistId,
        edit: PlaylistEdit,
    ) -> Result<()> {
        let parts = [
            ("/api/playlist/update/name", "name", edit.title),
            (
                "/api/playlist/tags/update",
                "tags",
                edit.tags.join(";").into(),
            ),
            ("/api/playlist/desc/update", "desc", edit.description),
        ];
        let params = parts
            .iter()
            .fold(Params::default(), |params, (path, name, text)| {
                let text = Value::from(&**text);
                params.with(*path, format!(r#"{{"id":"{id}","{name}":{text}}}"#))
            });
        let reply = self.change(Request::new("/api/batch", params), &[]).await?;

        // The whole counts as done even when none of its parts is.
        let answers: HashMap<String, &RawValue> = reply.read()?;
        for (path, ..) in parts {
            let head: Head = answers
                .get(path)
                .and_then(|answer| serde_json::from_str(answer.get()).ok())
                .ok_or_else(|| Error::new(ErrorKind::Protocol, format!("{path}: no answer")))?;
            let code = head.code.0.unwrap_or(refusal::OK);
            if code != refusal::OK {
                let message = head.msg.or(head.message);
                return Err(refusal::of_change(path, code, message.as_deref(), &[]));
            }
        }
        Ok(())
    }

    pub(super) async fn delete_playlist(self: Arc<Self>, id: PlaylistId) -> Result<()> {
        let epoch = self.state().epoch;
        let request = Request::new(
            "/api/playlist/delete",
            Params::default().with("pid", id.to_string()),
        );
        self.change(request, &[]).await?;
        self.note_list(epoch, id, None);
        Ok(())
    }

    pub(super) async fn set_playlist_subscribed(
        self: Arc<Self>,
        id: PlaylistId,
        subscribed: bool,
    ) -> Result<()> {
        let epoch = self.state().epoch;
        let path = if subscribed {
            "/api/playlist/subscribe"
        } else {
            "/api/playlist/unsubscribe"
        };
        let request = Request::new(path, Params::default().with("id", id.to_string()));
        self.change(request, &[]).await?;
        self.note_list(epoch, id, subscribed.then_some(PlaylistKind::Subscribed));
        Ok(())
    }

    pub(super) async fn publish_playlist(self: Arc<Self>, id: PlaylistId) -> Result<()> {
        let request = Request::new(
            "/api/playlist/update/privacy",
            Params::default()
                .with("id", id.to_string())
                .with("privacy", PUBLIC),
        );
        self.change(request, &[]).await.map(drop)
    }

    /// Adds songs, takes them out, or puts them in the order of `songs`.
    pub(super) async fn change_tracks(
        self: Arc<Self>,
        id: PlaylistId,
        change: &'static str,
        songs: Vec<SongId>,
    ) -> Result<()> {
        if songs.is_empty() {
            return Ok(());
        }
        let request = Request::new(
            "/api/v1/playlist/manipulate/tracks",
            Params::default()
                .with("op", change)
                .with("pid", id.to_string())
                .with("trackIds", id_list(songs)),
        );
        self.change(request, &[(IN_IT_ALREADY, ErrorKind::Duplicate)])
            .await
            .map(drop)
    }

    /// Keeps what is known of the account's lists right, since where to ask for
    /// a playlist depends on it.
    fn note_list(&self, epoch: u64, id: PlaylistId, kind: Option<PlaylistKind>) {
        let mut state = self.state();
        if state.epoch != epoch {
            return;
        }
        if let Some(lists) = &mut state.lists {
            match kind {
                Some(kind) => lists.insert(id, kind),
                None => lists.remove(&id),
            };
        }
    }
}
