//! Comments on a private playlist, which nobody else should see.

use lapis_model::{Comment, CommentId, CommentOrder, PlaylistId, Social, Thread};

use crate::{
    common::Outcome,
    playlist::{CREATE, DELETE},
    walk::{DEVICES, LISTS, Step, Undo, Walk, expect},
};

const WORDS: &str = "测试";

const COMMENTS: &str = "read   /api/v1/resource/comments/*";

pub const STEPS: [Step; 7] = [
    Step {
        what: "Check the current state",
        requests: &[LISTS, DEVICES],
        run: |walk| {
            walk.look_at_playlists()?;
            walk.look_at_devices()
        },
    },
    CREATE,
    Step {
        what: "Add a comment to it",
        requests: &[COMMENTS, "CHANGE /api/resource/comments/add", COMMENTS],
        run: Walk::comment,
    },
    Step {
        what: "Reply to it",
        requests: &[COMMENTS, "CHANGE /api/v1/resource/comments/reply", COMMENTS],
        run: Walk::reply,
    },
    Step {
        what: "Like the first comment, then unlike it",
        requests: &[
            COMMENTS,
            "CHANGE /api/v1/comment/like",
            COMMENTS,
            "CHANGE /api/v1/comment/unlike",
            COMMENTS,
        ],
        run: Walk::like_comment,
    },
    Step {
        what: "Delete the reply, then the first comment",
        requests: &[
            COMMENTS,
            "CHANGE /api/resource/comments/delete",
            COMMENTS,
            "CHANGE /api/resource/comments/delete",
            COMMENTS,
        ],
        run: Walk::uncomment,
    },
    DELETE,
];

impl Walk {
    /// Returns the comments, newest first.
    fn comments(&self, list: PlaylistId) -> Outcome<Vec<Comment>> {
        let thread = Thread::Playlist(list);
        let comments = self.api.comments(thread, CommentOrder::Latest, None);
        Ok(self.get(comments)?.page.items)
    }

    /// Returns the first comment, and the reply if there is one.
    fn ours(&self) -> Outcome<(Comment, Option<Comment>)> {
        let comments = self.comments(self.list()?)?;
        let is_mine = |comment: &Comment| comment.author.id == self.me && &*comment.text == WORDS;
        expect(
            comments.iter().all(is_mine),
            "all of them are from this test",
        )?;
        let count = comments.len();
        let (replies, mut firsts): (Vec<_>, Vec<_>) = comments
            .into_iter()
            .partition(|comment| comment.quote.is_some());
        match (firsts.pop(), replies.into_iter().next()) {
            (Some(first), reply) if count == 1 + usize::from(reply.is_some()) => Ok((first, reply)),
            _ => Err(format!("FAILED: one comment and its reply, but found {count}").into()),
        }
    }

    fn comment(&mut self) -> Outcome<()> {
        let list = self.list()?;
        expect(self.comments(list)?.is_empty(), "there are no comments")?;
        self.undos.push(Undo::DeleteComments(list));
        let thread = Thread::Playlist(list);
        let written = self.get(self.api.add_comment(thread, WORDS.into()))?;
        let (first, reply) = self.ours()?;
        expect(
            first.id == written.id && reply.is_none(),
            "it is there, without a reply",
        )
    }

    fn reply(&mut self) -> Outcome<()> {
        let thread = Thread::Playlist(self.list()?);
        // The last step loaded this comment but did not keep it.
        let (first, _) = self.ours()?;
        let written = self.get(self.api.reply_to_comment(thread, first.id, WORDS.into()))?;
        let (still, reply) = self.ours()?;
        expect(
            still.id == first.id && reply.is_some_and(|reply| reply.id == written.id),
            "it is there and quotes the first comment",
        )
    }

    fn like_comment(&mut self) -> Outcome<()> {
        let thread = Thread::Playlist(self.list()?);
        let (first, _) = self.ours()?;
        expect(!first.liked && first.like_count == 0, "it has no likes")?;
        self.get(self.api.set_comment_liked(thread, first.id, true))?;
        let (first, _) = self.ours()?;
        expect(first.liked && first.like_count == 1, "it has one like")?;
        self.get(self.api.set_comment_liked(thread, first.id, false))?;
        let (first, _) = self.ours()?;
        expect(!first.liked && first.like_count == 0, "it has no likes")
    }

    fn uncomment(&mut self) -> Outcome<()> {
        let list = self.list()?;
        let thread = Thread::Playlist(list);
        let (first, reply) = self.ours()?;
        let reply: CommentId = reply.ok_or("FAILED: there is a reply")?.id;
        self.get(self.api.delete_comment(thread, reply))?;
        let (still, reply) = self.ours()?;
        expect(
            still.id == first.id && reply.is_none(),
            "only the first comment is left",
        )?;
        self.get(self.api.delete_comment(thread, first.id))?;
        expect(self.comments(list)?.is_empty(), "there are no comments")?;
        self.undos.pop();
        Ok(())
    }

    /// Continues with the others if a comment cannot be deleted.
    pub fn delete_comments(&self, list: PlaylistId) -> Outcome<()> {
        let comments = self.comments(list)?;
        let mut failure = None;
        for comment in comments
            .iter()
            .filter(|comment| comment.author.id == self.me)
        {
            println!("CHANGE /api/resource/comments/delete");
            let deleted = self.api.delete_comment(Thread::Playlist(list), comment.id);
            if let Err(error) = self.get(deleted) {
                failure = Some(error);
            }
        }
        failure.map_or(Ok(()), Err)
    }
}
