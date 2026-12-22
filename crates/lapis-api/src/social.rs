//! Other people, and what they say.

use std::sync::Arc;

use lapis_model::{
    Answer, Comment, CommentId, CommentOrder, Comments, Cursor, Person, PlaylistKind,
    PlaylistSummary, Reactions, Result, Social, Thread, Track, UserId, UserProfile,
};

use crate::{Api, client::Client, unfinished::unfinished};

impl Social for Api {
    fn comments(
        &self,
        _thread: Thread,
        _order: CommentOrder,
        _from: Option<Cursor>,
    ) -> Answer<Comments> {
        unfinished("comments")
    }

    fn add_comment(&self, _thread: Thread, _text: Arc<str>) -> Answer<Comment> {
        unfinished("add_comment")
    }

    fn reply_to_comment(
        &self,
        _thread: Thread,
        _comment: CommentId,
        _text: Arc<str>,
    ) -> Answer<Comment> {
        unfinished("reply_to_comment")
    }

    fn set_comment_liked(&self, _thread: Thread, _comment: CommentId, _liked: bool) -> Answer<()> {
        unfinished("set_comment_liked")
    }

    fn reactions(&self, _track: Track) -> Answer<Reactions> {
        unfinished("reactions")
    }

    fn user(&self, _id: UserId) -> Answer<UserProfile> {
        unfinished("user")
    }

    fn user_playlists(&self, id: UserId) -> Answer<Vec<PlaylistSummary>> {
        self.run(move |client| client.user_playlists(id))
    }

    fn followed_users(&self, _id: UserId) -> Answer<Vec<Person>> {
        unfinished("followed_users")
    }

    fn set_user_followed(&self, _id: UserId, _followed: bool) -> Answer<()> {
        unfinished("set_user_followed")
    }
}

impl Client {
    async fn user_playlists(self: Arc<Self>, id: UserId) -> Result<Vec<PlaylistSummary>> {
        let lists = self.playlists_of(id).await?;
        let state = self.state();
        Ok(lists
            .into_iter()
            .map(|list| {
                // What it is to the account, not to the user asked about.
                let known = state.lists.as_ref();
                let kind = known.and_then(|known| known.get(&lapis_model::PlaylistId(list.id)));
                let kind = kind.copied().unwrap_or(PlaylistKind::Other);
                list.into_summary(kind)
            })
            .collect())
    }
}
