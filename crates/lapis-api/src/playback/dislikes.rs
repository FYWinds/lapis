//! Not wanting to hear a song again. The same for every place songs are
//! suggested in.

use std::sync::Arc;

use lapis_model::{DislikeAbout, DislikeReason, Error, ErrorKind, Result, SongId};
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

/// Only for showing; what can be chosen is in it.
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

/// Handed back as it came.
#[derive(Deserialize)]
#[serde(untagged)]
enum Id {
    Number(i64),
    Text(String),
}

/// These block something, which can be taken back. The others are opinions.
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

/// The two parts of a key made by [`ReasonRecord::into_reason`].
fn parts(reason: &DislikeReason) -> Result<(&str, &str)> {
    reason
        .key
        .split_once(' ')
        .ok_or_else(|| Error::new(ErrorKind::Protocol, "not a reason of the service"))
}

impl Client {
    /// `place` is the service's name for where the song was suggested.
    pub async fn dislike_reasons(
        self: &Arc<Self>,
        place: &'static str,
        song: SongId,
    ) -> Result<Vec<DislikeReason>> {
        let request = Request::new(
            "/api/common/resource/dislike/reason",
            Params::default()
                .with("targetId", song.to_string())
                .with("targetType", "song")
                .with("targetScene", place)
                .with("newVersion", true),
        );
        let reply: ReasonsReply = self.ask(&request).await?;
        let groups = reply.data.reason_options.usable(request.label())?;
        Ok(groups
            .into_iter()
            .flat_map(|group| group.child_options.items)
            .filter_map(ReasonRecord::into_reason)
            .collect())
    }

    /// The answer can hold a song that takes the place of this one.
    pub async fn dislike(
        self: &Arc<Self>,
        place: &'static str,
        song: SongId,
        alg: Option<&str>,
        reason: &DislikeReason,
    ) -> Result<Reply> {
        let (kind, id) = parts(reason)?;
        let mut params = Params::default()
            .with("targetId", song.to_string())
            .with("targetType", "song")
            .with("dislikeScene", place)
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
            let detail = "this dislike cannot be taken back";
            return Err(Error::new(ErrorKind::Refused, detail));
        }
        let (kind, ids) = match reason.about {
            DislikeAbout::Song => ("song", vec![song.to_string()]),
            DislikeAbout::Artist => {
                let (_, whom) = parts(&reason)?;
                let songs = self.clone().songs(vec![song]).await?;
                let artists = songs.iter().flat_map(|song| song.artists.iter());
                let mut ids: Vec<_> = artists
                    .filter(|artist| artist.id.0 != 0)
                    .map(|artist| artist.id.to_string())
                    .collect();
                // The reason seems to name the artist, but nothing says that it
                // always does. Without that it was about all of them.
                if ids.iter().any(|id| id == whom) {
                    ids.retain(|id| id == whom);
                }
                if ids.is_empty() {
                    let detail = "nobody known made this song";
                    return Err(Error::new(ErrorKind::NotFound, detail));
                }
                ("artist", ids)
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
