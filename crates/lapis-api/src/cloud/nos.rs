//! The service's own storage. A file is uploaded in consecutive pieces.

use bytes::Bytes;
use lapis_model::{Error, ErrorKind, Result};
use reqwest::{
    RequestBuilder, StatusCode,
    header::{CONTENT_TYPE, HeaderValue},
};
use serde::Deserialize;

use super::{REQUEST_LIMIT, content::Content};
use crate::{
    client::Client,
    params::escape,
    transport::{describe, header},
};

const PIECE_FIRST: u64 = 1024 * 1024;
const PIECE_MOST: u64 = 2 * 1024 * 1024;
/// The value the official client uses, not a typo for 2^18.
const PIECE_LEAST: u64 = 262_114;
/// Number of consecutive successful pieces after which the size increases.
const STREAK: u32 = 6;
const TRIES_PER_HOST: u32 = 2;

/// The destination of a file.
pub struct Target<'a> {
    /// Including the scheme. They are tried in order until one works.
    pub hosts: &'a [String],
    pub bucket: &'a str,
    pub key: &'a str,
    pub token: &'a str,
    pub content_type: Option<&'a str>,
    /// Sent unchanged as `Content-MD5`.
    pub content_md5: Option<&'a str>,
}

#[derive(Deserialize)]
struct PieceReply {
    offset: u64,
    context: String,
}

#[derive(Deserialize)]
struct OffsetReply {
    offset: u64,
}

enum Failed {
    /// Retrying does not help.
    ForGood(Error),
    Here(Error),
    /// Retrying on the same host does not help.
    OnThisHost(Error),
}

/// The size of the pieces, which increases while uploading works.
struct Pace {
    size: u64,
    streak: u32,
}

impl Pace {
    fn new() -> Self {
        Self {
            size: PIECE_FIRST,
            streak: 0,
        }
    }

    fn went_well(&mut self) {
        self.streak += 1;
        if self.streak == STREAK {
            self.streak = 0;
            self.size = (self.size + PIECE_LEAST).min(PIECE_MOST);
        }
    }

    fn failed(&mut self) {
        self.streak = 0;
        self.size = (self.size / 2).max(PIECE_LEAST);
    }
}

impl Client {
    pub async fn put_bytes(&self, target: &Target<'_>, bytes: Bytes) -> Result<()> {
        self.put_pieces(target, &Content::Bytes(bytes), None, &mut |_, _| {})
            .await
    }

    /// `context` is the storage's identifier for an earlier incomplete upload.
    /// `arrived` is called for every piece with the context to resume from and
    /// the number of bytes stored so far.
    pub async fn put_pieces(
        &self,
        target: &Target<'_>,
        content: &Content,
        context: Option<String>,
        arrived: &mut (dyn FnMut(&str, u64) + Send),
    ) -> Result<()> {
        let size = content.size();
        let (mut context, mut offset) = match context {
            Some(context) => match self.offset_of(target, &context, size).await {
                Some(offset) => {
                    arrived(&context, offset);
                    (Some(context), offset)
                }
                None => (None, 0),
            },
            None => (None, 0),
        };

        let mut hosts = target.hosts.iter();
        let mut host = hosts
            .next()
            .ok_or_else(|| refused(ErrorKind::Server, "no host to send to"))?;
        let mut tries = 0;
        let mut pace = Pace::new();
        while offset < size {
            let end = size.min(offset + pace.size);
            let piece = content.piece(offset..end)?;
            let sent = self
                .put_piece(host, target, offset, end == size, context.as_deref(), piece)
                .await;
            let error = match sent {
                Ok(reply) if reply.offset == end => {
                    arrived(&reply.context, end);
                    context = Some(reply.context);
                    offset = end;
                    tries = 0;
                    pace.went_well();
                    continue;
                }
                Ok(_) => return Err(refused(ErrorKind::Protocol, "a piece is missing")),
                Err(Failed::ForGood(error)) => return Err(error),
                Err(Failed::Here(error)) => {
                    tries += 1;
                    error
                }
                Err(Failed::OnThisHost(error)) => {
                    tries = TRIES_PER_HOST;
                    error
                }
            };
            log::debug!("{}", error.detail);
            pace.failed();
            if tries == TRIES_PER_HOST {
                tries = 0;
                host = hosts.next().ok_or(error)?;
            }
        }
        Ok(())
    }

    async fn put_piece(
        &self,
        host: &str,
        target: &Target<'_>,
        offset: u64,
        is_last: bool,
        context: Option<&str>,
        piece: Bytes,
    ) -> Result<PieceReply, Failed> {
        let mut query = format!("offset={offset}&complete={is_last}");
        if let Some(context) = context {
            query.push_str("&context=");
            query.extend(escape(context));
        }
        let mut request = self
            .to_storage(reqwest::Method::POST, host, target, &query)
            .map_err(Failed::ForGood)?;
        if let Some(kind) = target.content_type {
            let kind = header(kind.to_owned()).map_err(Failed::ForGood)?;
            request = request.header(CONTENT_TYPE, kind);
        }
        if let Some(digest) = target.content_md5 {
            let digest = header(digest.to_owned()).map_err(Failed::ForGood)?;
            request = request.header("content-md5", digest);
        }

        let broken = |error: reqwest::Error| {
            Failed::OnThisHost(refused(ErrorKind::Offline, describe(&error)))
        };
        let response = request.body(piece).send().await.map_err(broken)?;
        let status = response.status();
        if status == StatusCode::OK {
            let body = response.bytes().await.map_err(broken)?;
            return serde_json::from_slice(&body).map_err(|_| {
                Failed::ForGood(refused(ErrorKind::Protocol, "an unexpected answer"))
            });
        }
        let error = refused(ErrorKind::Server, &format!("HTTP {}", status.as_u16()));
        Err(match status.as_u16() {
            // 520: the service refused to be notified about the file.
            400 | 403 | 520 => Failed::ForGood(error),
            500 | 799 | 899 => Failed::OnThisHost(error),
            _ => Failed::Here(error),
        })
    }

    /// Returns how much of an earlier upload is stored. `None` means starting
    /// over, which is always possible.
    async fn offset_of(&self, target: &Target<'_>, context: &str, size: u64) -> Option<u64> {
        let mut query = String::from("uploadContext&context=");
        query.extend(escape(context));
        for host in target.hosts {
            let request = self
                .to_storage(reqwest::Method::GET, host, target, &query)
                .ok()?;
            let Ok(response) = request.send().await else {
                continue;
            };
            match response.status() {
                StatusCode::OK => {
                    let body = response.bytes().await.ok()?;
                    let reply: OffsetReply = serde_json::from_slice(&body).ok()?;
                    return Some(reply.offset).filter(|&offset| offset <= size);
                }
                StatusCode::NOT_FOUND => return None,
                _ => {}
            }
        }
        None
    }

    fn to_storage(
        &self,
        method: reqwest::Method,
        host: &str,
        target: &Target<'_>,
        query: &str,
    ) -> Result<RequestBuilder> {
        let mut address = format!("{host}/");
        address.extend(escape(target.bucket));
        address.push('/');
        address.extend(escape(target.key));
        address.push('?');
        address.push_str(query);
        address.push_str("&version=1.0");
        let mut token: HeaderValue = header(target.token.to_owned())?;
        token.set_sensitive(true);
        Ok(self
            .lines()
            .files
            .request(method, self.reach(&address)?)
            .timeout(REQUEST_LIMIT)
            .header("x-nos-token", token))
    }
}

fn refused(kind: ErrorKind, detail: &str) -> Error {
    Error::new(kind, format!("storage: {detail}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_never_shrink_to_nothing() {
        let mut pace = Pace::new();
        for _ in 0..30 {
            pace.failed();
        }
        assert_eq!(pace.size, PIECE_LEAST);
    }
}
