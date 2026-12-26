//! Marks songs as disliked. This works the same way everywhere songs are
//! recommended.

use std::sync::Arc;

use lapis_model::{DislikeAbout, DislikeReason, Error, ErrorKind, MetIn, Result, SongId};
use serde::Deserialize;

use crate::{
    client::Client,
    params::Params,
    records::json::{List, lax, text},
    transport::{Reply, Request},
};

#[derive(Deserialize)]
struct ReasonsReply {
    #[serde(default, deserialize_with = "lax")]
    data: ReasonsRecord,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReasonsRecord {
    #[serde(default)]
    reason_options: List<GroupRecord>,
}

/// Groups are only for display. The reasons to choose from are inside.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GroupRecord {
    #[serde(default)]
    child_options: List<ReasonRecord>,
}

#[derive(Deserialize)]
struct ReasonRecord {
    reason: Option<Arc<str>>,
    id: Id,
    #[serde(rename = "type")]
    kind: String,
}

/// Sent back exactly as it was received.
#[derive(Deserialize)]
#[serde(untagged)]
enum Id {
    Number(i64),
    Text(String),
}

/// These block something, which can be undone. The others are only feedback.
const BY_SONG: &str = "dislike:song";
const BY_ARTIST: &str = "dislike:artist";

impl ReasonRecord {
    fn into_reason(self) -> Option<DislikeReason> {
        let id = match self.id {
            Id::Number(id) => id.to_string(),
            Id::Text(id) => id,
        };
        Some(DislikeReason {
            label: text(self.reason)?,
            about: match &*self.kind {
                BY_ARTIST => DislikeAbout::Artist,
                _ => DislikeAbout::Song,
            },
            key: format!("{} {id}", self.kind).into(),
            undoable: matches!(&*self.kind, BY_SONG | BY_ARTIST),
        })
    }
}

/// Splits a key made by [`ReasonRecord::into_reason`] into its two parts.
fn parts(reason: &DislikeReason) -> Result<(&str, &str)> {
    reason
        .key
        .split_once(' ')
        .ok_or_else(|| Error::new(ErrorKind::Protocol, "invalid dislike reason"))
}

/// The service's name for the place where the song was recommended.
fn place(met: MetIn) -> &'static str {
    match met {
        MetIn::Daily => "DAILY_SONG",
        MetIn::Roam => "PRIVATE_FM",
        MetIn::Listed => "songOperation",
    }
}

impl Client {
    pub async fn dislike_reasons(
        self: &Arc<Self>,
        song: SongId,
        met: MetIn,
    ) -> Result<Vec<DislikeReason>> {
        let request = Request::new(
            "/api/common/resource/dislike/reason",
            Params::default()
                .with("targetId", song.to_string())
                .with("targetType", "song")
                .with("targetScene", place(met))
                .with("newVersion", true),
        );
        let reply: ReasonsReply = self.ask(&request).await?;
        let groups = reply.data.reason_options.usable(request.label())?;
        Ok(groups
            .into_iter()
            .flat_map(|group| group.child_options.readable(request.label()).0)
            .filter_map(ReasonRecord::into_reason)
            .collect())
    }

    /// The answer can contain a replacement for the song.
    pub async fn dislike(
        self: &Arc<Self>,
        met: MetIn,
        song: SongId,
        alg: Option<&str>,
        reason: &DislikeReason,
    ) -> Result<Reply> {
        let (kind, id) = parts(reason)?;
        let mut params = Params::default()
            .with("targetId", song.to_string())
            .with("targetType", "song")
            .with("dislikeScene", place(met))
            .with("dislikeReasonType", kind)
            .with("dislikeReasonId", id)
            .with("filterResourceIds", "[]");
        if let Some(alg) = alg {
            params = params.with("alg", alg);
        }
        let request = Request::new(
            "/api/common/feed/resource/dislike",
            params.with("newVersion", true),
        );
        self.change(request, &[]).await
    }

    pub async fn undo_dislike(self: Arc<Self>, song: SongId, reason: DislikeReason) -> Result<()> {
        if !reason.undoable {
            let detail = "this dislike cannot be undone";
            return Err(Error::new(ErrorKind::Refused, detail));
        }
        let (kind, ids) = match reason.about {
            DislikeAbout::Song => ("song", vec![song.to_string()]),
            DislikeAbout::Artist => {
                let (_, whom) = parts(&reason)?;
                let songs = self.clone().songs(vec![song]).await?;
                let artists = songs.iter().flat_map(|song| song.artists.iter());
                // The reason seems to contain the artist's ID, but this may not
                // always be so. Any other artist may have been disliked
                // earlier.
                let id = artists
                    .filter_map(|artist| Some(artist.id?.to_string()))
                    .find(|id| id == whom)
                    .ok_or_else(|| {
                        let detail = "the reason does not name an artist of this song";
                        Error::new(ErrorKind::NotFound, detail)
                    })?;
                ("artist", vec![id])
            }
        };
        let request = Request::new(
            "/api/music-blacklist/delete",
            Params::default()
                .with("contentType", kind)
                .with("contentIdList", ids),
        );
        self.change(request, &[]).await.map(drop)
    }
}
