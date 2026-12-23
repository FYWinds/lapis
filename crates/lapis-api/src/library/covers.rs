//! Changes the cover of a playlist.

use std::{sync::Arc, time::Duration};

use bytes::Bytes;
use lapis_model::{Artwork, Error, ErrorKind, PlaylistId, Result};
use md5::{Digest, Md5};
use reqwest::header::USER_AGENT;
use serde::Deserialize;

use crate::{
    client::{Client, Epoch},
    cloud::nos::Target,
    crypto::hex,
    params::Params,
    records::{
        json::{loose, number, text},
        pictures::picture,
    },
    transport::{Request, header},
};

/// Requests an upload slot in the storage. Not encrypted, and on a different
/// host than the other endpoints.
const PLACE: &str = "/api/nos/token/alloc";
const PLACE_HOST: &str = "https://music.163.com";
const PLACE_QUERY: &str =
    "filename=cover.jpg&ext=jpg&type=image&bucket=yyimgs&local=false&nos_product=0";
const PLACE_TIMEOUT: Duration = Duration::from_secs(30);
const STORAGE_HOST: &str = "https://nosup-hz1.127.net";

#[derive(Deserialize)]
struct PlaceReply {
    #[serde(default, deserialize_with = "loose")]
    data: Option<Place>,
    /// Another name for `data`.
    #[serde(default, deserialize_with = "loose")]
    result: Option<Place>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Place {
    bucket: String,
    object_key: String,
    token: String,
    /// The ID of the uploaded image.
    #[serde(deserialize_with = "number")]
    doc_id: u64,
    #[serde(default, deserialize_with = "loose")]
    outer_url: Option<Arc<str>>,
}

#[derive(Deserialize)]
struct CoverReply {
    #[serde(default, deserialize_with = "loose")]
    url: Option<Arc<str>>,
}

impl Client {
    pub(super) async fn set_playlist_cover(
        self: Arc<Self>,
        id: PlaylistId,
        file: Bytes,
    ) -> Result<Artwork> {
        let epoch = self.own_list(id).await?;
        let place = self.cover_place(epoch).await?;
        let digest = hex(&Md5::digest(&file));
        let target = Target {
            hosts: &[STORAGE_HOST.to_owned()],
            bucket: &place.bucket,
            key: &place.object_key,
            token: &place.token,
            content_type: Some("image/jpeg"),
            content_md5: Some(&digest),
        };
        self.put_bytes(&target, file).await?;

        let request = Request::new(
            "/api/playlist/cover/update",
            Params::default()
                .with("id", id.to_string())
                .with("coverImgId", place.doc_id.to_string()),
        )
        .during(epoch);
        let reply = self.change(request, &[]).await?;
        // The cover has been changed, whatever the answer looks like.
        let url = reply.read::<CoverReply>().ok().and_then(|reply| reply.url);
        Ok(picture(text(url).or(place.outer_url)))
    }

    async fn cover_place(self: &Arc<Self>, epoch: Epoch) -> Result<Place> {
        let agent = header(self.start().await.version.user_agent.clone())?;
        let target = format!("{PLACE}?{PLACE_QUERY}");
        let reply = self
            .ask_elsewhere(PLACE_HOST, &target, PLACE, epoch, |request| {
                request.timeout(PLACE_TIMEOUT).header(USER_AGENT, agent)
            })
            .await?
            .accept_change(&[])?;
        let places: PlaceReply = reply.read()?;
        places
            .data
            .or(places.result)
            .ok_or_else(|| Error::new(ErrorKind::Protocol, format!("{PLACE}: no upload slot")))
    }
}
