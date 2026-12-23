//! Sends requests: their format, headers and cookies, and reading the answers.

use std::{
    borrow::Cow,
    fmt::{Display, Write},
    io,
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError},
    time::Instant,
};

use lapis_device::Identity;
use lapis_model::{Error, ErrorKind, Result};
use reqwest::{
    Method, RequestBuilder, StatusCode,
    header::{
        ACCEPT, CONTENT_TYPE, COOKIE, HeaderMap, HeaderName, HeaderValue, SET_COOKIE, USER_AGENT,
    },
};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex as AsyncMutex;

use crate::{
    Ways,
    client::{Client, Engine, Epoch, Tuning},
    cookies::{self, Jar},
    crypto, endpoints,
    gate::Health,
    params::{Extras, Params},
    proxy::{Exit, Lines, Proxy},
    records::json::{Head, what_is_wrong, without_repetition},
    refusal,
    turns::Turns,
};

/// How often a request is sent before the service is considered unreachable.
const ATTEMPTS: u32 = 3;

pub struct Request {
    /// Starts with `/api/`.
    path: Cow<'static, str>,
    /// Names the endpoint in logs, because `path` can identify a user.
    label: &'static str,
    params: Params,
    /// For endpoints that require proof that the user is human.
    check_token: Option<String>,
    route: Route,
    /// Do not retry when the connection breaks.
    once: bool,
    /// The session the request belongs to. It is not sent with any other.
    epoch: Option<Epoch>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Route {
    ByHealth,
    Unsigned,
    Signed,
}

impl Request {
    /// For an endpoint with a fixed path. Its special requirements are looked
    /// up in [`endpoints`].
    pub fn new(path: &'static str, params: Params) -> Self {
        Self::to(path.into(), path, params)
    }

    /// For endpoints whose path ends in an ID or similar. `label` replaces the
    /// path in logs and errors, for example `/api/user/follow/*`.
    pub fn below(prefix: &str, last: impl Display, label: &'static str, params: Params) -> Self {
        Self::to(format!("{prefix}{last}").into(), label, params)
    }

    /// For a path that is determined at runtime.
    pub fn to(path: Cow<'static, str>, label: &'static str, params: Params) -> Self {
        // The token cannot be obtained here. The official client also sends an
        // empty one until it has its first.
        let check_token = endpoints::is_checked(&path).then(String::new);
        Self {
            path,
            label,
            params,
            check_token,
            route: Route::ByHealth,
            once: false,
            epoch: None,
        }
    }

    /// The name of the endpoint in logs and errors.
    pub fn label(&self) -> &'static str {
        self.label
    }

    pub fn with_check_token(mut self, token: String) -> Self {
        self.check_token = Some(token);
        self
    }

    pub fn routed(mut self, route: Route) -> Self {
        self.route = route;
        self
    }

    pub fn once(mut self) -> Self {
        self.once = true;
        self
    }

    /// For the last of several steps: sends the request only if the session is
    /// still the one from the first step.
    pub fn during(mut self, epoch: Epoch) -> Self {
        self.epoch = Some(epoch);
        self
    }

    pub fn epoch(&self) -> Option<Epoch> {
        self.epoch
    }
}

pub struct Reply {
    pub set_cookies: Vec<String>,
    /// Also [`refusal::OK`] if the answer has no code or a code of zero.
    pub code: i64,
    pub message: Option<String>,
    label: &'static str,
    body: String,
    /// The corrected body, if the original could not be parsed.
    merged: OnceLock<String>,
}

impl Reply {
    fn open(label: &'static str, set_cookies: Vec<String>, body: Vec<u8>) -> Result<Self> {
        let length = body.len();
        let body = crypto::open_answer(body).map_err(|reason| {
            let detail = format!("{label}: answer of {length} bytes: {reason}");
            Error::new(ErrorKind::Protocol, detail)
        })?;
        let mut reply = Self {
            set_cookies,
            code: refusal::OK,
            message: None,
            label,
            body,
            merged: OnceLock::new(),
        };
        let head: Head = reply.read()?;
        let message = head.msg.or(head.message);
        if let Some(code) = head.code.0.filter(|&code| code != 0) {
            reply.code = code;
        }
        reply.message = message;
        Ok(reply)
    }

    pub fn accept(self) -> Result<Self> {
        if self.code == refusal::OK {
            return Ok(self);
        }
        Err(refusal::of_question(
            self.label,
            self.code,
            self.message.as_deref(),
        ))
    }

    pub fn accept_change(self, known: &[(i64, ErrorKind)]) -> Result<Self> {
        let is_known = known.iter().any(|(code, _)| *code == self.code);
        if self.code == refusal::OK || self.code == refusal::DONE && !is_known {
            return Ok(self);
        }
        Err(refusal::of_change(
            self.label,
            self.code,
            self.message.as_deref(),
            known,
        ))
    }

    pub fn read<'a, T: Deserialize<'a>>(&'a self) -> Result<T> {
        let read = serde_json::from_str(&self.body).or_else(|error| {
            match without_repetition(&self.body, &error) {
                Some(merged) => serde_json::from_str(self.merged.get_or_init(|| merged)),
                None => Err(error),
            }
        });
        read.map_err(|error| {
            // The original error quotes values.
            let detail = format!(
                "{}: unexpected answer at {}:{}: {}",
                self.label,
                error.line(),
                error.column(),
                what_is_wrong(&error)
            );
            Error::new(ErrorKind::Protocol, detail)
        })
    }
}

pub struct Received {
    headers: HeaderMap,
    body: Vec<u8>,
    /// For the log: how the request was sent, and how long it took.
    note: String,
}

/// An arbitrary address in mainland China. The service trusts this header more
/// than the actual source address.
const MAINLAND: HeaderValue = HeaderValue::from_static("118.88.88.88");

pub struct Transport {
    /// The current system version. Unlike the identity, it can change between
    /// runs.
    osver: String,
    /// The official client generates this when it opens a page. Here it is
    /// generated once per run.
    visit: String,
    exit: Mutex<Exit>,
    ways: Mutex<Ways>,
    turns: Turns,
    #[cfg(feature = "probe")]
    pub care: crate::probe::Care,
}

impl Transport {
    pub fn new(proxy: Proxy, ways: Ways, tuning: &Tuning) -> io::Result<Self> {
        let letters: String = crypto::random::<6>()
            .iter()
            .map(|byte| char::from(b'a' + byte % 26))
            .collect();
        Ok(Self {
            osver: lapis_device::os_version(),
            visit: format!("WEVNSM=1.0.0; WNMCID={letters}.{}.01.0", cookies::now()),
            exit: Mutex::new(Exit::new(proxy, tuning)?),
            ways: Mutex::new(ways),
            turns: Turns::default(),
            #[cfg(feature = "probe")]
            care: Default::default(),
        })
    }

    fn ways(&self) -> MutexGuard<'_, Ways> {
        self.ways.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The device as the service sees it.
pub struct Device {
    pub identity: Identity,
    /// The part of the device's cookies that does not change.
    cookies: String,
    /// Held while the device registers. `true` if the registration was refused.
    pub visitor: AsyncMutex<bool>,
}

impl Device {
    pub fn new(identity: Identity, transport: &Transport) -> Self {
        // The manufacturer's name for the machine must not terminate the
        // cookie.
        let mode: String = identity
            .mode
            .chars()
            .filter(|c| !c.is_control() && *c != ';')
            .collect();
        let cookies = format!(
            "os=pc; deviceId={}; channel=netease; clientSign={}; mode={mode}; osver={}",
            identity.device_id, identity.client_sign, transport.osver
        );
        Self {
            identity,
            cookies,
            visitor: AsyncMutex::new(false),
        }
    }
}

impl Client {
    pub fn lines(&self) -> Arc<Lines> {
        let exit = &self.transport.exit;
        exit.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .lines(&self.tuning)
    }

    /// Requests in progress are not affected.
    pub fn set_proxy(&self, proxy: Proxy) -> io::Result<()> {
        let new = Exit::new(proxy, &self.tuning)?;
        let exit = &self.transport.exit;
        *exit.lock().unwrap_or_else(PoisonError::into_inner) = new;
        Ok(())
    }

    pub async fn try_proxy(&self, proxy: Proxy) -> Result<()> {
        let unusable = |error: io::Error| Error::new(ErrorKind::Refused, error.to_string());
        let lines = Exit::new(proxy, &self.tuning)
            .map_err(unusable)?
            .lines(&self.tuning);
        let answer = lines.http.head(&self.tuning.base).send().await;
        // Any answer means that the service was reached, unless the proxy sent
        // it.
        match answer {
            Ok(answer) if answer.status() == StatusCode::PROXY_AUTHENTICATION_REQUIRED => Err(
                Error::new(ErrorKind::Denied, "the proxy requires another login"),
            ),
            Ok(_) => Ok(()),
            Err(error) => Err(Error::new(ErrorKind::Offline, describe(&error))),
        }
    }

    /// Retries a request whose connection failed, and returns an `Offline`
    /// error if that does not help.
    async fn deliver(
        &self,
        request: reqwest::Request,
        label: &str,
        once: bool,
    ) -> Result<(HeaderMap, Vec<u8>)> {
        let mut attempt = 1;
        loop {
            let copy = request.try_clone().expect("a text body can be cloned");
            #[cfg(feature = "probe")]
            let turn = self.transport.care.turn().await?;
            let answer = {
                let _turn = self.transport.turns.take().await;
                self.go_out(copy).await
            };
            #[cfg(feature = "probe")]
            if let Some(turn) = turn {
                let answer = answer.as_ref().ok();
                turn.look(label, answer.map(|(status, _, body)| (*status, &**body)));
            }
            let error = match answer {
                Ok((StatusCode::OK, headers, body)) => return Ok((headers, body)),
                Ok((status, _, body)) => {
                    let mut detail = format!("{label}: HTTP {}", status.as_u16());
                    // The body may contain a reason.
                    if let Some((code, message)) = reason(body) {
                        let _ = write!(detail, ", code {code} {message}");
                    }
                    log::debug!("{detail}");
                    return Err(Error::new(ErrorKind::Server, detail));
                }
                Err(error) => error,
            };
            log::debug!("{label}: attempt {attempt}: {}", describe(&error));
            // The request may have arrived before the connection broke.
            let is_risky = once && !error.is_connect();
            if attempt == ATTEMPTS || is_risky {
                let detail = format!("{label}: {}", describe(&error));
                return Err(Error::new(ErrorKind::Offline, detail));
            }
            attempt += 1;
        }
    }

    async fn go_out(
        &self,
        request: reqwest::Request,
    ) -> Result<(StatusCode, HeaderMap, Vec<u8>), reqwest::Error> {
        let mut response = self.lines().http.execute(request).await?;
        let status = response.status();
        let headers = std::mem::take(response.headers_mut());
        let body = response.bytes().await?.into();
        Ok((status, headers, body))
    }
}

impl Client {
    /// Sends a request and reads the answer. `jar` replaces the stored cookies.
    /// In either case the caller has to store new cookies.
    pub async fn exchange(
        self: &Arc<Self>,
        engine: &Arc<Engine>,
        request: &Request,
        jar: Option<&Jar>,
    ) -> Result<Reply> {
        let received = self.round_trip(engine, request, jar).await?;
        let set_cookies = received
            .headers
            .get_all(SET_COOKIE)
            .iter()
            .filter_map(|line| line.to_str().ok().map(str::to_owned))
            .collect();

        let size = received.body.len();
        let reply = Reply::open(request.label, set_cookies, received.body)?;
        let Reply {
            label, code, body, ..
        } = &reply;
        let text = body.len();
        log::debug!(
            "{label}: HTTP 200, code {code}, {size} bytes for {text}, {}",
            received.note
        );
        Ok(reply)
    }

    pub async fn round_trip(
        self: &Arc<Self>,
        engine: &Arc<Engine>,
        request: &Request,
        jar: Option<&Jar>,
    ) -> Result<Received> {
        let path = request
            .path
            .strip_prefix("/api/")
            .ok_or_else(|| Error::new(ErrorKind::Protocol, "not a path of the service"))?;
        let check_token = request.check_token.as_deref();
        let cache_key = endpoints::is_keyed(&request.path)
            .then(|| crypto::cache_key(&request.params, check_token));
        let extras = Extras {
            check_token,
            cache_key: cache_key.as_deref(),
        };
        let query = cache_key.as_deref().map(crypto::cache_key_query);

        let mut route = request.route;
        loop {
            let sealed = self.seal(engine, &request.params, extras, route).await;
            if route == Route::Signed && sealed.is_none() {
                return Err(Error::new(
                    ErrorKind::Protocol,
                    "there is no key to sign with",
                ));
            }
            let signed = sealed.is_some();
            let body = sealed.unwrap_or_else(|| {
                let header = self.device_header(engine, check_token);
                crypto::unsigned_body(&request.path, &request.params.json(extras, &header))
            });
            let form = if signed { "xeapi" } else { "eapi" };
            let target = format!("/{form}/{path}");

            let health = engine
                .signing()
                .map_or(Health::Local, |signing| signing.gate().health());
            let reason = if signed { None } else { Some(health.reason()) };
            let headers = self.headers(engine, request, jar, &target, reason)?;
            let url = format!(
                "{}{target}{}",
                self.tuning.base,
                query.as_deref().unwrap_or_default()
            );
            let url = url
                .parse()
                .map_err(|_| Error::new(ErrorKind::Protocol, "not an address"))?;
            let mut http = reqwest::Request::new(Method::POST, url);
            *http.headers_mut() = headers;
            *http.body_mut() = Some(body.into());

            let started = Instant::now();
            let (headers, body) = self.deliver(http, request.label, request.once).await?;
            let note = format!(
                "{form} {}, {} ms",
                reason.unwrap_or("signed"),
                started.elapsed().as_millis()
            );
            let accepted = !signed || self.judge(engine, &headers);
            // A rejected request has an empty body. Otherwise the request was
            // processed, and that must not happen twice.
            let is_answered = request.once && !body.is_empty();
            if !accepted && !is_answered && route == Route::ByHealth {
                // The server rejected the signature, but accepts the same
                // request unsigned.
                log::debug!("{}: HTTP 200, rejected, {note}", request.label);
                route = Route::Unsigned;
                continue;
            }
            return Ok(Received {
                headers,
                body,
                note,
            });
        }
    }

    /// Sends a request to a host of the service that expects a different
    /// format. `form` completes the request. It is sent once, and only if the
    /// session of `epoch` is still active.
    ///
    /// `target` is the path that is sent, `label` the endpoint's own path.
    pub async fn ask_elsewhere(
        self: &Arc<Self>,
        host: &str,
        target: &str,
        label: &'static str,
        epoch: Epoch,
        form: impl FnOnce(RequestBuilder) -> RequestBuilder,
    ) -> Result<Reply> {
        let engine = self.start().await;
        let path = target.split_once('?').map_or(target, |(path, _)| path);
        let mut cookie = header(self.cookies_of(&engine, Some(epoch), path)?)?;
        cookie.set_sensitive(true);
        let request = self
            .lines()
            .files
            .post(self.reach(&format!("{host}{target}"))?)
            .header(COOKIE, cookie);
        #[cfg(feature = "probe")]
        let turn = self.transport.care.turn().await?;
        let answer = fetch(form(request)).await;
        #[cfg(feature = "probe")]
        if let Some(turn) = turn {
            let answer = answer.as_ref().ok();
            turn.look(label, answer.map(|(status, body)| (*status, &**body)));
        }
        let body = answer
            .and_then(succeeded)
            .map_err(|error| Error::new(error.kind, format!("{label}: {}", error.detail)))?;
        let reply = Reply::open(label, Vec::new(), body)?;
        log::debug!("{label}: HTTP 200, code {}", reply.code);
        Ok(reply)
    }

    /// Returns the headers in the order in which the official client sends
    /// them. `reason` is why the request is not signed.
    fn headers(
        &self,
        engine: &Engine,
        request: &Request,
        jar: Option<&Jar>,
        target: &str,
        reason: Option<&'static str>,
    ) -> Result<HeaderMap> {
        let version = &engine.version;
        // Version 0 means that there is no configuration snapshot.
        let config = format!(
            r#"{{"{}":{{"version":0,"appver":"{}"}}}}"#,
            version.mconfig_key, version.appver
        );
        let mut cookie = header(match jar {
            Some(jar) => self.cookie_line(engine, jar, target),
            None => self.cookies_of(engine, request.epoch, target)?,
        })?;
        cookie.set_sensitive(true);

        let mut headers = HeaderMap::with_capacity(12);
        headers.insert(USER_AGENT, header(version.user_agent.clone())?);
        headers.insert(ACCEPT, HeaderValue::from_static("*/*"));
        headers.insert(COOKIE, cookie);
        headers.insert(
            CONTENT_TYPE,
            HeaderValue::from_static("application/x-www-form-urlencoded"),
        );
        headers.insert(HeaderName::from_static("mconfig-info"), header(config)?);

        let mut add = |name, value| {
            headers.insert(
                HeaderName::from_static(name),
                HeaderValue::from_static(value),
            )
        };
        match reason {
            None => {
                add("x-client-enc-state", "ENCRYPTED");
            }
            Some(reason) => {
                add("x-client-enc-state", "DEGRADE");
                add("x-degrade-reason", reason);
            }
        }
        if let Some(token) = request
            .check_token
            .as_ref()
            .filter(|token| !token.is_empty())
        {
            let mut token = header(token.clone())?;
            token.set_sensitive(true);
            headers.insert(HeaderName::from_static("x-anticheattoken"), token);
        }
        if let Some(scene) = endpoints::scene(&request.path) {
            for (name, value) in [
                ("x-demote-scene", scene),
                ("x-embedded-cached", "false"),
                ("x-last-cached", "false"),
            ] {
                headers.insert(
                    HeaderName::from_static(name),
                    HeaderValue::from_static(value),
                );
            }
        }
        let ways = *self.transport.ways();
        if ways.from_mainland {
            headers.insert(HeaderName::from_static("x-real-ip"), MAINLAND);
        }
        if ways.compress {
            // Compresses the answer before it is encrypted. The usual header
            // only compresses the encrypted data, which has little effect.
            headers.insert(
                HeaderName::from_static("x-aeapi"),
                HeaderValue::from_static("true"),
            );
        }
        Ok(headers)
    }

    /// Applies to new requests.
    pub fn set_ways(&self, ways: Ways) {
        *self.transport.ways() = ways;
    }

    /// Returns the stored cookies. Fails if `epoch` is over or if the device
    /// has changed since.
    pub fn cookies_of(
        &self,
        engine: &Engine,
        epoch: Option<Epoch>,
        target: &str,
    ) -> Result<String> {
        // Checked under the same lock, so that the request is not sent with the
        // cookies of a user who signs in later.
        let state = self.state();
        if epoch.is_some_and(|epoch| epoch != state.epoch()) {
            let detail = "the session has changed";
            return Err(Error::new(ErrorKind::SignedOut, detail));
        }
        if !Arc::ptr_eq(&state.device, &engine.device) {
            let detail = "the device has changed";
            return Err(Error::new(ErrorKind::Server, detail));
        }
        Ok(self.cookie_line(engine, &state.saved.cookies, target))
    }

    fn cookie_line(&self, engine: &Engine, jar: &Jar, target: &str) -> String {
        let device = &engine.device.cookies;
        let visit = &self.transport.visit;
        let mut line = String::with_capacity(2048);
        // Writing to a string cannot fail.
        let _ = write!(line, "{device}; appver={}; {visit}", engine.version.appver);
        let now = cookies::now();
        jar.write(target, now, &mut line);
        line
    }

    /// The description of the device in the body of unsigned requests.
    fn device_header(&self, engine: &Engine, check_token: Option<&str>) -> String {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Header<'a> {
            client_sign: &'a str,
            os: &'a str,
            appver: &'a str,
            device_id: &'a str,
            request_id: u32,
            osver: &'a str,
            #[serde(rename = "X-antiCheatToken", skip_serializing_if = "Option::is_none")]
            check_token: Option<&'a str>,
        }

        let header = Header {
            client_sign: &engine.device.identity.client_sign,
            os: "pc",
            appver: &engine.version.appver,
            device_id: &engine.device.identity.device_id,
            request_id: 0,
            osver: &self.transport.osver,
            check_token,
        };
        serde_json::to_string(&header).expect("a struct of text and numbers always serializes")
    }
}

pub fn header(value: String) -> Result<HeaderValue> {
    HeaderValue::try_from(value.into_bytes()).map_err(|_| {
        Error::new(
            ErrorKind::Protocol,
            "the device or the session contains characters that are not allowed in a header",
        )
    })
}

/// Sends a request and returns the body if the status is 200.
pub async fn receive(request: RequestBuilder) -> Result<Vec<u8>> {
    fetch(request).await.and_then(succeeded)
}

async fn fetch(request: RequestBuilder) -> Result<(StatusCode, Vec<u8>)> {
    let broken = |error: reqwest::Error| Error::new(ErrorKind::Offline, describe(&error));
    let response = request.send().await.map_err(broken)?;
    let status = response.status();
    Ok((status, response.bytes().await.map_err(broken)?.into()))
}

fn succeeded((status, body): (StatusCode, Vec<u8>)) -> Result<Vec<u8>> {
    if status != StatusCode::OK {
        let detail = format!("HTTP {}", status.as_u16());
        return Err(Error::new(ErrorKind::Server, detail));
    }
    Ok(body)
}

fn reason(body: Vec<u8>) -> Option<(i64, String)> {
    let text = crypto::open_answer(body).ok()?;
    let head: Head = serde_json::from_str(&text).ok()?;
    Some((head.code.0?, head.msg.or(head.message).unwrap_or_default()))
}

/// Omits the URL, which does not help the reader.
pub fn describe(error: &reqwest::Error) -> &'static str {
    if error.is_timeout() {
        "timed out"
    } else if error.is_connect() {
        "cannot connect"
    } else {
        "the connection broke"
    }
}
