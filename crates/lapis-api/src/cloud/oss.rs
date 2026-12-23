//! The other storage the service uses, rented from Alibaba Cloud. Small files
//! are uploaded in one request, others in parts that can be sent concurrently.

use std::{collections::BTreeMap, fmt::Write, time::SystemTime};

use base64::{Engine, engine::general_purpose::STANDARD};
use bytes::Bytes;
use futures_util::stream::{self, StreamExt};
use hmac::{Hmac, KeyInit, Mac};
use lapis_model::{Error, ErrorKind, Result};
use reqwest::{
    Method, StatusCode,
    header::{AUTHORIZATION, DATE, ETAG, HeaderMap, HeaderName},
};
use sha1::Sha1;

use super::{REQUEST_LIMIT, content::Content};
use crate::{
    client::Client,
    params::escape,
    transport::{describe, header},
};

const PART: u64 = 1024 * 1024;
const PARTS_AT_ONCE: usize = 3;
const ATTEMPTS: u32 = 3;

/// The destination of a file, with temporary credentials for it.
pub struct Slot<'a> {
    pub endpoint: &'a str,
    pub bucket: &'a str,
    pub key: &'a str,
    pub id: &'a str,
    pub secret: &'a str,
    pub token: &'a str,
}

/// A multipart upload and its completed parts, each with the ETag the storage
/// returned for it.
#[derive(Clone)]
pub struct Parts {
    pub upload: String,
    pub done: BTreeMap<u32, String>,
}

pub enum News<'a> {
    /// The storage's ID for the upload.
    Begun(&'a str),
    /// The number and the ETag of a part.
    Arrived(u32, &'a str),
}

struct Received {
    headers: HeaderMap,
    body: Bytes,
}

impl Client {
    /// `parts` are the parts of an earlier attempt. `heard` is called for every
    /// change with the number of bytes stored so far. It is not called for
    /// small files.
    ///
    /// Fails with [`NotFound`](ErrorKind::NotFound) if the storage no longer
    /// has the earlier attempt.
    pub async fn put_parts(
        &self,
        slot: &Slot<'_>,
        content: &Content,
        parts: Option<Parts>,
        heard: &mut (dyn FnMut(News<'_>, u64) + Send),
    ) -> Result<()> {
        let size = content.size();
        if size <= PART {
            self.ask_storage(slot, Method::PUT, "", content.piece(0..size)?)
                .await?;
            return Ok(());
        }

        let Parts { upload, mut done } = match parts {
            Some(parts) => parts,
            None => Parts {
                upload: self.begin_parts(slot).await?,
                done: BTreeMap::new(),
            },
        };
        let range = |number: u32| {
            let start = u64::from(number - 1) * PART;
            start..size.min(start + PART)
        };
        let length = |number: u32| range(number).end - range(number).start;
        let mut sent: u64 = done.keys().map(|&number| length(number)).sum();
        heard(News::Begun(&upload), sent);

        let count = u32::try_from(size.div_ceil(PART))
            .map_err(|_| refused(ErrorKind::Refused, "the file is too large"))?;
        // Created before the stream, for the reason given at
        // `batches::collect`.
        let missing: Vec<_> = (1..=count)
            .filter(|number| !done.contains_key(number))
            .map(|number| self.put_part(slot, content, range(number), number, &upload))
            .collect();
        let mut sending = stream::iter(missing).buffer_unordered(PARTS_AT_ONCE);
        while let Some(part) = sending.next().await {
            let (number, tag) = part?;
            sent += length(number);
            heard(News::Arrived(number, &tag), sent);
            done.insert(number, tag);
        }

        let mut list = String::from("<CompleteMultipartUpload>");
        for (number, tag) in &done {
            // Writing to a string cannot fail.
            let _ = write!(
                list,
                "<Part><PartNumber>{number}</PartNumber><ETag>{tag}</ETag></Part>"
            );
        }
        list.push_str("</CompleteMultipartUpload>");
        let query = format!("uploadId={upload}");
        self.ask_storage(slot, Method::POST, &query, list.into())
            .await
            .map(drop)
    }

    async fn begin_parts(&self, slot: &Slot<'_>) -> Result<String> {
        let received = self
            .ask_storage(slot, Method::POST, "uploads", Bytes::new())
            .await?;
        let text = String::from_utf8_lossy(&received.body);
        let name = text
            .split_once("<UploadId>")
            .and_then(|(_, rest)| rest.split_once("</UploadId>"))
            .map(|(name, _)| name.trim().to_owned());
        name.filter(|name| !name.is_empty())
            .ok_or_else(|| refused(ErrorKind::Protocol, "the upload has no ID"))
    }

    async fn put_part(
        &self,
        slot: &Slot<'_>,
        content: &Content,
        range: std::ops::Range<u64>,
        number: u32,
        upload: &str,
    ) -> Result<(u32, String)> {
        // Read only when it is sent, so that only a few parts are in memory.
        let piece = content.piece(range)?;
        let query = format!("partNumber={number}&uploadId={upload}");
        let received = self.ask_storage(slot, Method::PUT, &query, piece).await?;
        let tag = received.headers.get(ETAG).and_then(|tag| tag.to_str().ok());
        let tag = tag.ok_or_else(|| refused(ErrorKind::Protocol, "a part has no ETag"))?;
        Ok((number, tag.to_owned()))
    }

    /// The names in `query` must be in alphabetical order.
    async fn ask_storage(
        &self,
        slot: &Slot<'_>,
        method: Method,
        query: &str,
        body: Bytes,
    ) -> Result<Received> {
        let url = self.reach(&address(slot, query))?;
        let mut attempt = 1;
        loop {
            // Signed for each attempt: a signature is only valid for a few
            // minutes.
            let date = httpdate::fmt_http_date(SystemTime::now());
            let signature = sign(
                slot.secret,
                &text_to_sign(slot, method.as_str(), &date, query),
            );
            let mut headers = HeaderMap::with_capacity(3);
            headers.insert(DATE, header(date)?);
            for (name, value) in [
                (AUTHORIZATION, format!("OSS {}:{signature}", slot.id)),
                (
                    HeaderName::from_static("x-oss-security-token"),
                    slot.token.to_owned(),
                ),
            ] {
                let mut value = header(value)?;
                value.set_sensitive(true);
                headers.insert(name, value);
            }
            let request = self
                .lines()
                .files
                .request(method.clone(), url.clone())
                .timeout(REQUEST_LIMIT)
                .headers(headers)
                .body(body.clone());

            let error = match receive(request).await {
                Ok((StatusCode::OK, received)) => return Ok(received),
                Ok((status, _)) => {
                    let detail = format!("HTTP {}", status.as_u16());
                    let kind = if status == StatusCode::NOT_FOUND {
                        ErrorKind::NotFound
                    } else {
                        ErrorKind::Server
                    };
                    let error = refused(kind, &detail);
                    if !status.is_server_error() {
                        return Err(error);
                    }
                    error
                }
                Err(error) => refused(ErrorKind::Offline, describe(&error)),
            };
            log::debug!("{}, attempt {attempt}", error.detail);
            if attempt == ATTEMPTS {
                return Err(error);
            }
            attempt += 1;
        }
    }
}

async fn receive(
    request: reqwest::RequestBuilder,
) -> Result<(StatusCode, Received), reqwest::Error> {
    let mut response = request.send().await?;
    let status = response.status();
    let headers = std::mem::take(response.headers_mut());
    let body = response.bytes().await?;
    Ok((status, Received { headers, body }))
}

/// Always uses HTTPS, regardless of the scheme the service sent.
fn address(slot: &Slot, query: &str) -> String {
    let endpoint = slot
        .endpoint
        .split_once("://")
        .map_or(slot.endpoint, |(_, host)| host)
        .trim_end_matches('/');
    let mut address = format!("https://{}.{endpoint}", slot.bucket);
    for part in slot.key.split('/') {
        address.push('/');
        address.extend(escape(part));
    }
    if !query.is_empty() {
        address.push('?');
        address.push_str(query);
    }
    address
}

fn text_to_sign(slot: &Slot, method: &str, date: &str, query: &str) -> String {
    let Slot {
        bucket, key, token, ..
    } = slot;
    let mark = if query.is_empty() { "" } else { "?" };
    // The empty lines are for a digest and a content type, which these requests
    // do not have.
    format!("{method}\n\n\n{date}\nx-oss-security-token:{token}\n/{bucket}/{key}{mark}{query}")
}

fn sign(secret: &str, text: &str) -> String {
    let mut code =
        Hmac::<Sha1>::new_from_slice(secret.as_bytes()).expect("keys can have any length");
    code.update(text.as_bytes());
    STANDARD.encode(code.finalize().into_bytes())
}

fn refused(kind: ErrorKind, detail: &str) -> Error {
    Error::new(kind, format!("rented storage: {detail}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signatures_match_the_published_example() {
        let text = "PUT\nODBGOERFMDMzQTczRUY3NUE3NzA5QzdFNUYzMDQxNEM=\ntext/html\n\
                    Thu, 17 Nov 2005 18:49:58 GMT\nx-oss-magic:abracadabra\n\
                    x-oss-meta-author:foo@bar.com\n/oss-example/nelson";
        assert_eq!(
            sign("OtxrzxIsfpFjA7SwPzILwy8Bw21TLhquhboDYROV", text),
            "26NBxoKdsyly4EDv6inkoDft/yA="
        );
    }

    #[test]
    fn what_is_signed_names_the_file_as_it_is() {
        let slot = Slot {
            endpoint: "http://oss.example/",
            bucket: "b",
            key: "dir/a b.mp3",
            id: "i",
            secret: "s",
            token: "t",
        };
        assert_eq!(
            text_to_sign(&slot, "PUT", "now", "partNumber=1&uploadId=u"),
            "PUT\n\n\nnow\nx-oss-security-token:t\n/b/dir/a b.mp3?partNumber=1&uploadId=u"
        );
        assert_eq!(
            address(&slot, "uploads"),
            "https://b.oss.example/dir/a%20b.mp3?uploads"
        );
        assert_eq!(address(&slot, ""), "https://b.oss.example/dir/a%20b.mp3");
    }
}
