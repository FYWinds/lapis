//! Loads audio data from the file hosts.

use std::{
    ops::Range,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::{Duration, Instant},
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
};

use super::{member_number, named, nominal_rate};
use crate::{
    client::Client,
    clock::{Clock, timeout},
    crypto,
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

/// Number of chunks buffered for the reader. A larger buffer would download
/// data that may never be needed.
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
            return Err(refused(
                ErrorKind::Protocol,
                "the range is outside the file",
            ));
        }
        let duration = media.duration.unwrap_or(duration);
        let mut url = address(&media.url)?;
        let headers = self
            .audio_headers(&media, &range, duration, purpose)
            .await?;

        let mut failure = refused(ErrorKind::Offline, "no host is available");
        for (at, host) in hosts(&url).into_iter().enumerate() {
            if at > 0 {
                self.tuning.clock.sleep(self.host_pause()).await;
            }
            // This only fails for URLs without a host, and this one has one.
            let _ = url.set_host(Some(&host));
            #[cfg(test)]
            if let Some(port) = self.tuning.files {
                url.set_scheme("http")
                    .expect("https can be changed to http");
                url.set_port(Some(port)).expect("the URL has a host");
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

    /// Waits for the first bytes. Until then, another host can take over
    /// without the caller noticing.
    async fn open(
        &self,
        url: Url,
        headers: HeaderMap,
        range: &Range<u64>,
        size: u64,
    ) -> Result<Sound, Failed> {
        let here = |detail: &str| Failed::Here(refused(ErrorKind::Offline, detail));

        let request = self.lines().files.get(url).headers(headers).send();
        let mut response = timeout(&*self.tuning.clock, self.tuning.connect_timeout, request)
            .await
            .ok_or_else(|| here("timed out"))?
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
            let error = refused(ErrorKind::Protocol, "the answer has a different range");
            return Err(Failed::Everywhere(error));
        }

        let (clock, silence) = (self.tuning.clock.clone(), self.tuning.silence);
        let first = match next(&mut response, &*clock, silence).await {
            Ok(Some(piece)) => piece,
            Ok(None) => return Err(here("the answer is empty")),
            Err(reason) => return Err(here(reason)),
        };
        let (pieces, received) = mpsc::channel(PIECES_AHEAD);
        let transfer = tokio::spawn(transfer(response, clock, silence, first, pieces));
        Ok(Sound {
            pieces: received,
            left: range.end - range.start,
            transfer: transfer.abort_handle(),
        })
    }

    /// Returns the headers in the order in which the official client sends
    /// them, and no others, because these hosts must not learn who is
    /// listening. Downloads have one header less.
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
        // Both ends are inclusive.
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

    /// Returns a random pause of one to two times the minimum.
    fn host_pause(&self) -> Duration {
        let [byte] = crypto::random();
        let shortest = self.tuning.host_pause;
        shortest + shortest * u32::from(byte) / 255
    }
}

enum Failed {
    /// Another host may work.
    Here(Error),
    Everywhere(Error),
}

fn refused(kind: ErrorKind, detail: &str) -> Error {
    Error::new(kind, format!("audio: {detail}"))
}

/// Always uses HTTPS and only accepts the service's own hosts, because the URL
/// comes from outside.
fn address(text: &str) -> Result<Url> {
    let wrong = || refused(ErrorKind::Protocol, "not a URL of the service");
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

/// Returns the host of the URL, followed by those that can replace it.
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

/// `Content-Range` must have the requested start and the size of the file. A
/// shorter range is accepted: the stream then ends early with an error.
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

/// The tag that the hosts log for a transfer. The official client's experiments
/// are written the way it does when the user is not in any group.
fn trace_tag(
    appver: &str,
    media: &Media,
    kind: &str,
    membership: Membership,
    purpose: Purpose,
) -> String {
    let rate = match media.quality {
        // Differs from the rate used everywhere else.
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

/// Returns the next bytes, or an error if none arrive within `silence`. A slow
/// connection is kept as long as it delivers data. This is only called when the
/// reader wants more, so the reader's pauses do not count.
async fn next(
    response: &mut Response,
    clock: &dyn Clock,
    silence: Duration,
) -> Result<Option<Bytes>, &'static str> {
    match timeout(clock, silence, response.chunk()).await {
        Some(piece) => piece.map_err(|error| describe(&error)),
        None => Err("no data for too long"),
    }
}

/// Passes chunks on as fast as the reader takes them.
async fn transfer(
    mut response: Response,
    clock: Arc<dyn Clock>,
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
        piece = next(&mut response, &*clock, silence).await;
    }
}

struct Sound {
    pieces: Receiver<Result<Bytes>>,
    /// Number of bytes still to come. Also zero after an error.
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
                    Err(refused(ErrorKind::Protocol, "more bytes than requested"))
                }
                Some(item) => item,
                // Also happens when the client is closed during the transfer.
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
    use std::convert::Infallible;

    use futures_util::{StreamExt, stream};
    use http_body_util::StreamBody;
    use hyper::body::Frame;
    use lapis_model::{SongId, Track};

    use super::*;
    use crate::tests::{clock::TestClock, glance};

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
            "https://m7.music.126.net:8443/x.mp3",
            "https://m7.music.126.net@example.org/x.mp3",
            "file://m7.music.126.net/x.mp3",
        ] {
            let error = address(text).expect_err(text);
            assert_eq!(error.kind, ErrorKind::Protocol);
            assert!(!error.detail.contains("x.mp3"));
        }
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
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(CONTENT_RANGE, HeaderValue::from_static(text));
            assert_eq!(is_expected(&headers, &(10..20), 100), expected, "{text}");
        }
        assert!(!is_expected(&HeaderMap::new(), &(10..20), 100));
    }

    #[test]
    fn only_a_silent_host_is_given_up() {
        let brought = ["second", "third"].map(|piece| Ok::<_, Infallible>(Frame::data(piece)));
        let brought =
            stream::iter(brought.map(|piece| piece.map(|piece| piece.map_data(Bytes::from))));
        let body = StreamBody::new(brought.chain(stream::pending()));
        let response = hyper::Response::new(reqwest::Body::wrap(body)).into();
        let clock = Arc::new(TestClock::default());
        let silence = Duration::from_secs(10);
        let (sender, mut received) = mpsc::channel(1);
        let first = Bytes::from("first");
        let mut transfer = Box::pin(transfer(response, clock.clone(), silence, first, sender));
        let mut take = || received.try_recv().ok();

        // The reader may pause for any length of time.
        for piece in ["first", "second"] {
            assert_eq!(glance(&mut transfer), None);
            clock.advance(3 * silence);
            assert_eq!(glance(&mut transfer), None);
            assert_eq!(take(), Some(Ok(piece.into())));
        }
        assert_eq!(glance(&mut transfer), None);
        assert_eq!(take(), Some(Ok("third".into())));

        // The host has to keep sending.
        clock.advance(silence / 2);
        assert_eq!(glance(&mut transfer), None);
        assert_eq!(take(), None);
        clock.advance(silence / 2);
        assert_eq!(glance(&mut transfer), Some(()));
        let error = take().expect("an end").expect_err("nothing came");
        assert_eq!(error.kind, ErrorKind::Offline);
    }
}
