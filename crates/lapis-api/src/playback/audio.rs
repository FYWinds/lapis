//! The sound itself, from the hosts that serve files.

use std::{
    ops::Range,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use bytes::Bytes;
use futures_util::Stream;
use lapis_model::{
    AudioRequest, AudioStream, Container, Error, ErrorKind, Media, Membership, Purpose, Quality,
    Result,
};
use reqwest::{
    Response, StatusCode, Url,
    header::{ACCEPT, CONTENT_RANGE, HeaderMap, HeaderName, HeaderValue, RANGE, USER_AGENT},
};
use tokio::{
    sync::mpsc::{self, Receiver, Sender},
    task::AbortHandle,
    time::{Instant, sleep, timeout},
};

use super::{member_number, named, nominal_rate};
use crate::{
    client::Client,
    transport::{describe, header},
};

const DOMAIN: &str = ".music.126.net";

/// Hosts that serve the same files under the same paths.
pub const HOST_GROUPS: [&[&str]; 4] = [
    &["m7", "m8", "m9"],
    &["m1", "m2"],
    &["m701", "m801"],
    &["m703", "m803"],
];

/// Pieces waiting for the reader. More would only be read ahead of somebody
/// who may never want them.
const PIECES_AHEAD: usize = 4;

impl Client {
    pub async fn audio(self: Arc<Self>, request: AudioRequest) -> Result<AudioStream> {
        let AudioRequest {
            media,
            range,
            duration,
            purpose,
        } = request;
        if range.is_empty() || range.end > media.size {
            return Err(refused(ErrorKind::Protocol, "not a part of the file"));
        }
        let duration = media.duration.unwrap_or(duration);
        let mut url = address(&media.url)?;
        let headers = self
            .audio_headers(&media, &range, duration, purpose)
            .await?;

        let mut failure = refused(ErrorKind::Offline, "no host to ask");
        for (at, host) in hosts(&url).into_iter().enumerate() {
            if at > 0 {
                sleep(self.host_pause()?).await;
            }
            // Only refused for addresses without a host, and this one has one.
            let _ = url.set_host(Some(&host));
            #[cfg(test)]
            if let Some(port) = self.tuning.files {
                url.set_scheme("http").expect("both are for the web");
                url.set_port(Some(port)).expect("it has a host");
            }
            let started = Instant::now();

            let opened = self
                .open(url.clone(), headers.clone(), &range, media.size)
                .await;
            let outcome = match &opened {
                Ok(_) => "HTTP 206",
                Err(Failed::Here(error) | Failed::Everywhere(error)) => &*error.detail,
            };
            log::debug!(
                "{host}: {outcome}, bytes {} to {}, {} ms",
                range.start,
                range.end,
                started.elapsed().as_millis()
            );
            match opened {
                Ok(sound) => return Ok(Box::pin(sound)),
                Err(Failed::Everywhere(error)) => return Err(error),
                Err(Failed::Here(error)) => failure = error,
            }
        }
        Err(failure)
    }

    /// Gets as far as the first bytes: until then another host can take over
    /// unnoticed.
    async fn open(
        &self,
        url: Url,
        headers: HeaderMap,
        range: &Range<u64>,
        size: u64,
    ) -> Result<Sound, Failed> {
        let here = |detail: &str| Failed::Here(refused(ErrorKind::Offline, detail));

        let request = self.lines().files.get(url).headers(headers).send();
        let mut response = timeout(self.tuning.connect_timeout, request)
            .await
            .map_err(|_| here("timed out"))?
            .map_err(|error| here(describe(&error)))?;
        match response.status() {
            StatusCode::PARTIAL_CONTENT => {}
            StatusCode::FORBIDDEN => {
                let error = refused(ErrorKind::Expired, "HTTP 403");
                return Err(Failed::Everywhere(error));
            }
            status => {
                let error = refused(ErrorKind::Server, &format!("HTTP {}", status.as_u16()));
                return Err(if status.is_success() {
                    Failed::Everywhere(Error::new(ErrorKind::Protocol, error.detail))
                } else {
                    Failed::Here(error)
                });
            }
        }
        if !is_expected(response.headers(), range, size) {
            let error = refused(ErrorKind::Protocol, "another part than asked for");
            return Err(Failed::Everywhere(error));
        }

        let silence = self.tuning.silence;
        let first = match next(&mut response, silence).await {
            Ok(Some(piece)) => piece,
            Ok(None) => return Err(here("no bytes")),
            Err(reason) => return Err(here(reason)),
        };
        let (pieces, received) = mpsc::channel(PIECES_AHEAD);
        let transfer = tokio::spawn(transfer(response, silence, first, pieces));
        Ok(Sound {
            pieces: received,
            left: range.end - range.start,
            transfer: transfer.abort_handle(),
        })
    }

    /// The headers in the order the service's own client sends them, and none
    /// besides: these hosts are not to learn who is listening. Files to keep
    /// have one less.
    async fn audio_headers(
        self: &Arc<Self>,
        media: &Media,
        range: &Range<u64>,
        duration: Duration,
        purpose: Purpose,
    ) -> Result<HeaderMap> {
        let engine = self.start().await;
        let version = &engine.version;
        let membership = self
            .state()
            .account()
            .map_or(Membership::None, |account| account.membership);
        let (kind, _) = named(media.track)?;
        let tag = trace_tag(&version.appver, media, kind, membership, purpose);

        let mut headers = HeaderMap::with_capacity(5);
        // Both ends count.
        let part = format!("bytes={}-{}", range.start, range.end - 1);
        headers.insert(RANGE, header(part)?);
        headers.insert(USER_AGENT, header(version.user_agent.clone())?);
        headers.insert(ACCEPT, HeaderValue::from_static("*/*"));
        if purpose != Purpose::Download {
            let info = format!("{};{}", media.size, duration.as_millis());
            headers.insert(HeaderName::from_static("x-song-info"), header(info)?);
        }
        headers.insert(HeaderName::from_static("x-cdn-trace-tag"), header(tag)?);
        Ok(headers)
    }

    /// Between one and two times the shortest pause.
    fn host_pause(&self) -> Result<Duration> {
        let mut byte = [0];
        getrandom::fill(&mut byte)
            .map_err(|_| refused(ErrorKind::Storage, "the system has no random numbers"))?;
        let shortest = self.tuning.host_pause;
        Ok(shortest + shortest * u32::from(byte[0]) / 255)
    }
}

enum Failed {
    /// Another host may do better.
    Here(Error),
    Everywhere(Error),
}

fn refused(kind: ErrorKind, detail: &str) -> Error {
    Error::new(kind, format!("audio: {detail}"))
}

/// Encrypted whatever the service wrote, and nowhere but to its own hosts: the
/// address comes from outside.
fn address(text: &str) -> Result<Url> {
    let wrong = || refused(ErrorKind::Protocol, "not an address of the service");
    let mut url = Url::parse(text).map_err(|_| wrong())?;
    let is_ours = url.host_str().is_some_and(|host| host.ends_with(DOMAIN))
        && matches!(url.scheme(), "http" | "https")
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none();
    if !is_ours {
        return Err(wrong());
    }
    url.set_scheme("https").map_err(|()| wrong())?;
    Ok(url)
}

/// The host of the address, then those that can stand in for it.
fn hosts(url: &Url) -> Vec<String> {
    let host = url.host_str().unwrap_or_default();
    let name = host.strip_suffix(DOMAIN).unwrap_or_default();
    let group = HOST_GROUPS.into_iter().find(|group| group.contains(&name));
    let others = group
        .unwrap_or_default()
        .iter()
        .filter(|other| **other != name)
        .map(|other| format!("{other}{DOMAIN}"));
    [host.to_owned()].into_iter().chain(others).collect()
}

/// `Content-Range` has to name the start asked for and the size of the file.
/// Less than asked for is fine: the stream then ends early and says so.
fn is_expected(headers: &HeaderMap, range: &Range<u64>, size: u64) -> bool {
    let read = || {
        let text = headers.get(CONTENT_RANGE)?.to_str().ok()?;
        let (part, total) = text.trim().strip_prefix("bytes ")?.split_once('/')?;
        let (first, last) = part.split_once('-')?;
        let number = |text: &str| text.trim().parse::<u64>().ok();
        Some((number(first)?, number(last)?, number(total)?))
    };
    read().is_some_and(|(first, last, total)| {
        first == range.start && last >= first && last < range.end && total == size
    })
}

/// What the hosts log about a transfer. The experiments the service's own
/// client takes part in are written the way it does without a group.
fn trace_tag(
    appver: &str,
    media: &Media,
    kind: &str,
    membership: Membership,
    purpose: Purpose,
) -> String {
    let rate = match media.quality {
        // Differs from its rate everywhere else.
        Quality::Sky => 4099,
        quality => nominal_rate(quality),
    };
    let member = member_number(membership);

    let purpose = match purpose {
        Purpose::Play => "audioplay_load",
        Purpose::Preload => "audioplay_preload",
        Purpose::Download => {
            return URL_SAFE_NO_PAD.encode(format!(
                "version={appver}&mark=app_music,bitrate_{rate}000,member_{member},network_wifi,\
                 os_pc,PH-PC-Xunlei-SDK-Strategy.none,playtype_{kind},audioscene_download"
            ));
        }
    };
    let format = match media.container {
        Some(Container::M4a) => ",audioformat_aac",
        _ => "",
    };

    URL_SAFE_NO_PAD.encode(format!(
        "version={appver}&mark=app_music,bitrate_{rate}000,member_{member},network_wifi,os_pc\
         {format},PH-PC-Cache-Switch.t1,PH-PC-RANGE-PLAY.none,PH-PC-Xunlei-SDK-Strategy.none,\
         playtype_{kind},audioscene_play,{purpose}"
    ))
}

/// The next bytes, unless none come for as long as `silence`. However slow, a
/// connection that brings something is left alone. Only asked when the reader
/// wants more, so its pauses do not count.
async fn next(response: &mut Response, silence: Duration) -> Result<Option<Bytes>, &'static str> {
    match timeout(silence, response.chunk()).await {
        Ok(piece) => piece.map_err(|error| describe(&error)),
        Err(_) => Err("no bytes for too long"),
    }
}

/// Hands pieces over as fast as they are taken.
async fn transfer(
    mut response: Response,
    silence: Duration,
    first: Bytes,
    pieces: Sender<Result<Bytes>>,
) {
    let mut piece = Ok(Some(first));
    loop {
        let (item, more) = match piece {
            Ok(Some(piece)) => (Ok(piece), true),
            Ok(None) => return,
            Err(reason) => (Err(refused(ErrorKind::Offline, reason)), false),
        };
        if pieces.send(item).await.is_err() || !more {
            return;
        }
        piece = next(&mut response, silence).await;
    }
}

struct Sound {
    pieces: Receiver<Result<Bytes>>,
    /// Bytes still to come; zero also after an error.
    left: u64,
    transfer: AbortHandle,
}

impl Stream for Sound {
    type Item = Result<Bytes>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.left == 0 {
            return Poll::Ready(None);
        }
        self.pieces.poll_recv(cx).map(|item| {
            let item = match item {
                Some(Ok(piece)) if piece.len() as u64 > self.left => {
                    Err(refused(ErrorKind::Protocol, "more bytes than asked for"))
                }
                Some(item) => item,
                // Also when the client is closed under it.
                None => Err(refused(ErrorKind::Offline, "the connection broke")),
            };
            self.left -= match &item {
                Ok(piece) => piece.len() as u64,
                Err(_) => self.left,
            };
            Some(item)
        })
    }
}

impl Drop for Sound {
    fn drop(&mut self) {
        self.transfer.abort();
    }
}

#[cfg(test)]
mod tests {
    use lapis_model::{SongId, Track};

    use super::*;

    #[test]
    fn addresses_are_encrypted_and_ours() {
        let url = address("http://m701.music.126.net/2026/ab/x.flac?vuutv=a%2Bb").expect("ours");
        assert_eq!(
            url.as_str(),
            "https://m701.music.126.net/2026/ab/x.flac?vuutv=a%2Bb"
        );
        for text in [
            "https://music.126.net.example/x.mp3",
            "https://evilmusic.126.net/x.mp3",
            "https://127.0.0.1/x.mp3",
            "https://m7.music.126.net:8443/x.mp3",
            "https://a@m7.music.126.net/x.mp3",
            "https://m7.music.126.net@example.org/x.mp3",
            "file://m7.music.126.net/x.mp3",
            "x.mp3",
        ] {
            let error = address(text).expect_err(text);
            assert_eq!(error.kind, ErrorKind::Protocol);
            assert!(!error.detail.contains("x.mp3"));
        }
    }

    #[test]
    fn hosts_stand_in_only_for_their_group() {
        let of = |name: &str| {
            let url = address(&format!("https://{name}.music.126.net/x")).expect("ours");
            hosts(&url)
                .iter()
                .map(|host| host.strip_suffix(DOMAIN).expect("the domain").to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(of("m8"), ["m8", "m7", "m9"]);
        assert_eq!(of("m801"), ["m801", "m701"]);
        assert_eq!(of("m10"), ["m10"]);
    }

    fn media(quality: Quality, container: Container) -> Media {
        Media {
            track: Track::Song(SongId(1)),
            url: "".into(),
            quality,
            container: Some(container),
            size: 1,
            bitrate: 1,
            gain: None,
            peak: None,
            md5: None,
            valid_for: Duration::ZERO,
            duration: None,
            trial: None,
        }
    }

    #[test]
    fn trace_tags_match_the_reference() {
        let plain = media(Quality::Standard, Container::Mp3);
        assert_eq!(
            trace_tag(
                "3.1.43.205627",
                &plain,
                "song",
                Membership::None,
                Purpose::Play
            ),
            "dmVyc2lvbj0zLjEuNDMuMjA1NjI3Jm1hcms9YXBwX211c2ljLGJpdHJhdGVfMTI4MDAwLG1lbWJlcl8tMSxuZXR3b3JrX3dpZmksb3NfcGMsUEgtUEMtQ2FjaGUtU3dpdGNoLnQxLFBILVBDLVJBTkdFLVBMQVkubm9uZSxQSC1QQy1YdW5sZWktU0RLLVN0cmF0ZWd5Lm5vbmUscGxheXR5cGVfc29uZyxhdWRpb3NjZW5lX3BsYXksYXVkaW9wbGF5X2xvYWQ"
        );

        let text = |media: &Media, kind, purpose| {
            let tag = trace_tag("1", media, kind, Membership::Svip, purpose);
            String::from_utf8(URL_SAFE_NO_PAD.decode(tag).expect("base64")).expect("text")
        };
        let sky = media(Quality::Sky, Container::M4a);
        assert_eq!(
            text(&sky, "song", Purpose::Preload),
            "version=1&mark=app_music,bitrate_4099000,member_300,network_wifi,os_pc,audioformat_aac,PH-PC-Cache-Switch.t1,PH-PC-RANGE-PLAY.none,PH-PC-Xunlei-SDK-Strategy.none,playtype_song,audioscene_play,audioplay_preload"
        );

        assert_eq!(
            text(&sky, "dj", Purpose::Download),
            "version=1&mark=app_music,bitrate_4099000,member_300,network_wifi,os_pc,PH-PC-Xunlei-SDK-Strategy.none,playtype_dj,audioscene_download"
        );
    }

    #[test]
    fn only_the_part_asked_for_is_expected() {
        for (text, expected) in [
            ("bytes 10-19/100", true),
            ("bytes 10-14/100", true),
            ("bytes 0-19/100", false),
            ("bytes 10-20/100", false),
            ("bytes 10-19/101", false),
            ("bytes 10-19/*", false),
            ("bytes */100", false),
            ("10-19/100", false),
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(CONTENT_RANGE, HeaderValue::from_static(text));
            assert_eq!(is_expected(&headers, &(10..20), 100), expected, "{text}");
        }
        assert!(!is_expected(&HeaderMap::new(), &(10..20), 100));
    }
}
