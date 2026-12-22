//! Giving a playlist another cover.

use std::{fmt::Write, sync::Arc, time::Duration};

use bytes::Bytes;
use lapis_model::{Artwork, Error, ErrorKind, PlaylistId, Result};
use md5::{Digest, Md5};
use reqwest::{
    StatusCode,
    header::{COOKIE, USER_AGENT},
};
use serde::Deserialize;

use crate::{
    client::Client,
    cloud::nos::Target,
    params::Params,
    records::{
        json::{Head, loose, number, text},
        pictures::picture,
    },
    refusal,
    transport::{Request, describe, header},
};

/// Asks for a place in the storage. Neither encrypted nor on the host of the
/// other endpoints.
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
    /// Another name for the same.
    #[serde(default, deserialize_with = "loose")]
    result: Option<Place>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Place {
    bucket: String,
    object_key: String,
    token: String,
    /// What the picture is called from then on.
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
        self.state().signed_in()?;
        let place = self.cover_place().await?;
        let mut digest = String::with_capacity(32);
        for byte in Md5::digest(&file) {
            // Writing to a string cannot fail.
            let _ = write!(digest, "{byte:02x}");
        }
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
        );
        let reply = self.change(request, &[]).await?;
        // It is done, whatever the answer looks like.
        let url = reply.read::<CoverReply>().ok().and_then(|reply| reply.url);
        Ok(picture(text(url).or(place.outer_url)))
    }

    async fn cover_place(self: &Arc<Self>) -> Result<Place> {
        let failed = |kind, detail: &str| Error::new(kind, format!("{PLACE}: {detail}"));
        let version = &self.start().await.version;
        let mut cookie = header(self.cookie_line(version, None, PLACE))?;
        cookie.set_sensitive(true);
        let url = self.reach(&format!("{PLACE_HOST}{PLACE}?{PLACE_QUERY}"))?;
        let response = self
            .transport
            .files
            .post(url)
            .timeout(PLACE_TIMEOUT)
            .header(USER_AGENT, header(version.user_agent.clone())?)
            .header(COOKIE, cookie)
            .send()
            .await
            .map_err(|error| failed(ErrorKind::Offline, describe(&error)))?;
        let status = response.status();
        if status != StatusCode::OK {
            let detail = format!("HTTP {}", status.as_u16());
            return Err(failed(ErrorKind::Server, &detail));
        }
        let body = response
            .text()
            .await
            .map_err(|error| failed(ErrorKind::Offline, describe(&error)))?;
        let unexpected = |_| failed(ErrorKind::Protocol, "unexpected answer");
        let head: Head = serde_json::from_str(&body).map_err(unexpected)?;
        let code = head.code.0.unwrap_or(refusal::OK);
        if code != refusal::OK {
            let message = head.msg.or(head.message);
            return Err(refusal::of_change(PLACE, code, message.as_deref(), &[]));
        }
        let reply: PlaceReply = serde_json::from_str(&body).map_err(unexpected)?;
        reply
            .data
            .or(reply.result)
            .ok_or_else(|| failed(ErrorKind::Protocol, "no place in the answer"))
    }
}
