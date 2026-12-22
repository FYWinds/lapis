//! Requests on the wire: which form they take, what goes with them, and how the
//! answer is read.

use std::{
    borrow::Cow,
    fmt::{Display, Write},
    io,
    sync::{Arc, Mutex, OnceLock, PoisonError},
    time::{Duration, Instant},
};

use lapis_device::Identity;
use lapis_model::{Error, ErrorKind, Result};
use lapis_signer_api::{KeyRequestType, SealRequestIn};
use reqwest::{
    Method, RequestBuilder, StatusCode,
    header::{
        ACCEPT, CONTENT_TYPE, COOKIE, HeaderMap, HeaderName, HeaderValue, SET_COOKIE, USER_AGENT,
    },
};
use serde::{Deserialize, Serialize};
use tokio::{sync::Mutex as AsyncMutex, time::sleep};

use crate::{
    client::{Client, Engine, Tuning},
    cookies::{self, Jar},
    crypto, endpoints,
    gate::{Health, Keys},
    params::{Extras, Params},
    proxy::{Exit, Lines, Proxy},
    records::json::{Head, what_is_wrong, without_repetition},
    refusal,
};

/// How often one request is sent before the service counts as out of reach.
const ATTEMPTS: u32 = 3;

const PROBE_FIRST: Duration = Duration::from_secs(300);
const PROBE_LAST: Duration = Duration::from_secs(1200);

pub struct Request {
    /// Starts with `/api/`.
    path: Cow<'static, str>,
    /// Names the endpoint where `path` would name somebody.
    label: &'static str,
    params: Params,
    /// For the endpoints that want proof of a human.
    check_token: Option<String>,
    route: Route,
    /// Not to be repeated when the connection breaks.
    once: bool,
    /// Whose request it is; it does not go out as anybody else's.
    epoch: Option<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Route {
    ByHealth,
    Unsigned,
    Signed,
}

impl Request {
    /// For an endpoint with a path of its own. What else the endpoint wants is
    /// looked up in [`endpoints`].
    pub fn new(path: &'static str, params: Params) -> Self {
        Self::to(path.into(), path, params)
    }

    /// For the endpoints whose path ends in a number or the like. `label` takes
    /// its place in logs and errors: `/api/user/follow/*`.
    pub fn below(prefix: &str, last: impl Display, label: &'static str, params: Params) -> Self {
        Self::to(format!("{prefix}{last}").into(), label, params)
    }

    /// For a path that comes from elsewhere.
    pub fn to(path: Cow<'static, str>, label: &'static str, params: Params) -> Self {
        // There is no way to get a token here; an empty one says so, as the
        // service's own client does until it has its first.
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

    /// What to call the endpoint in logs and errors.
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

    /// For the last step of several: only for whoever was signed in at the
    /// first one.
    pub fn during(mut self, epoch: u64) -> Self {
        self.epoch = Some(epoch);
        self
    }

    pub fn epoch(&self) -> Option<u64> {
        self.epoch
    }
}

pub struct Reply {
    pub set_cookies: Vec<String>,
    /// [`refusal::OK`] also when the answer has none, or zero.
    pub code: i64,
    pub message: Option<String>,
    label: &'static str,
    body: String,
    /// The body once more, when it had to be put right.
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
            // The error itself quotes values.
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

struct Received {
    headers: HeaderMap,
    body: Vec<u8>,
    /// For the log: how the request went out, and how long it took.
    note: String,
}

pub struct Transport {
    /// The system of this run; unlike the identity it may be new every time.
    osver: String,
    /// Made up when a page of the service's own client opens; once per run here.
    visit: String,
    exit: Mutex<Exit>,
    #[cfg(feature = "probe")]
    pub care: crate::probe::Care,
}

impl Transport {
    pub fn new(proxy: Proxy, tuning: &Tuning) -> io::Result<Self> {
        let mut letters = [0; 6];
        getrandom::fill(&mut letters).map_err(io::Error::other)?;
        let letters: String = letters
            .iter()
            .map(|byte| char::from(b'a' + byte % 26))
            .collect();
        Ok(Self {
            osver: lapis_device::os_version(),
            visit: format!("WEVNSM=1.0.0; WNMCID={letters}.{}.01.0", cookies::now()),
            exit: Mutex::new(Exit::new(proxy, tuning)?),
            #[cfg(feature = "probe")]
            care: Default::default(),
        })
    }
}

/// Who the service takes this machine for.
pub struct Device {
    pub identity: Identity,
    /// What does not change about its cookies.
    cookies: String,
    /// Held while it registers; says whether that was turned down.
    pub visitor: AsyncMutex<bool>,
}

impl Device {
    pub fn new(identity: Identity, transport: &Transport) -> Self {
        // Whatever its maker called the machine must not end the cookie.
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

    /// What is under way goes on as it began.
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
        // Any answer has come all the way, but for that of the proxy itself.
        match answer {
            Ok(answer) if answer.status() == StatusCode::PROXY_AUTHENTICATION_REQUIRED => Err(
                Error::new(ErrorKind::Denied, "the proxy wants another login"),
            ),
            Ok(_) => Ok(()),
            Err(error) => Err(Error::new(ErrorKind::Offline, describe(&error))),
        }
    }

    /// Repeats a request whose connection failed, and says "offline" when that
    /// does not help.
    async fn deliver(
        &self,
        request: reqwest::Request,
        label: &str,
        once: bool,
    ) -> Result<(HeaderMap, Vec<u8>)> {
        let mut attempt = 1;
        loop {
            let copy = request
                .try_clone()
                .expect("a body that is text can be sent again");
            #[cfg(feature = "probe")]
            let turn = self.transport.care.turn().await?;
            let answer = self.go_out(copy).await;
            #[cfg(feature = "probe")]
            if let Some(turn) = turn {
                let answer = answer.as_ref().ok();
                turn.look(label, answer.map(|(status, _, body)| (*status, &**body)));
            }
            let error = match answer {
                Ok((StatusCode::OK, headers, body)) => return Ok((headers, body)),
                Ok((status, _, body)) => {
                    let mut detail = format!("{label}: HTTP {}", status.as_u16());
                    // Whatever refused may have said why.
                    if let Some((code, message)) = reason(body) {
                        let _ = write!(detail, ", code {code} {message}");
                    }
                    log::debug!("{detail}");
                    return Err(Error::new(ErrorKind::Server, detail));
                }
                Err(error) => error,
            };
            log::debug!("{label}: attempt {attempt}: {}", describe(&error));
            // It may have arrived before the connection broke.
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
    /// Sends a request and reads the answer. `jar` replaces the cookies kept
    /// here; new ones are left to the caller either way.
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

        let reply = Reply::open(request.label, set_cookies, received.body)?;
        let Reply { label, code, .. } = &reply;
        log::debug!("{label}: HTTP 200, code {code}, {}", received.note);
        Ok(reply)
    }

    async fn round_trip(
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
                return Err(Error::new(ErrorKind::Protocol, "nothing to sign with"));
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
            // What was turned down comes without a body. With one, somebody has
            // taken the request in, and that must not happen twice.
            let is_answered = request.once && !body.is_empty();
            if !accepted && !is_answered && route == Route::ByHealth {
                // The server did not take the signature. Without one it answers
                // the same question.
                log::debug!("{}: HTTP 200, turned down, {note}", request.label);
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

    /// Asks a host of the service that wants requests in another form than the
    /// usual one: `form` makes the rest of the request. Sent once, and only as
    /// whoever was signed in during `epoch`.
    ///
    /// `target` is the path as it goes out, `label` the endpoint's own.
    pub async fn ask_elsewhere(
        self: &Arc<Self>,
        host: &str,
        target: &str,
        label: &'static str,
        epoch: u64,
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

    /// The body of a signed request, or `None` when it has to go unsigned.
    async fn seal(
        &self,
        engine: &Engine,
        params: &Params,
        extras: Extras<'_>,
        route: Route,
    ) -> Option<String> {
        let signing = engine.signing()?;
        let Keys {
            blob,
            session,
            spare,
        } = {
            let mut gate = signing.gate();
            let wanted = match route {
                Route::ByHealth => gate.health() == Health::Normal,
                Route::Unsigned => false,
                Route::Signed => true,
            };
            wanted.then(|| gate.keys(Instant::now())).flatten()?
        };
        let input = SealRequestIn {
            query: params.query(extras),
            key_blob: blob.to_string(),
            session,
            nosession_key: spare,
        };
        match signing.signer.seal(&input).await {
            Ok(body) => Some(body),
            Err(error) => {
                log::warn!("the sign service failed, going on without: {error}");
                self.stop_signing(engine);
                None
            }
        }
    }

    /// Takes in what came with the answer to a signed request. Tells whether
    /// the request was accepted.
    fn judge(self: &Arc<Self>, engine: &Arc<Engine>, headers: &HeaderMap) -> bool {
        let Some(signing) = engine.signing() else {
            return true;
        };
        let text = |name| headers.get(name).and_then(|value| value.to_str().ok());
        let status = text("x-ud-sts").and_then(|status| status.trim().parse().ok());
        let verdict = {
            let mut gate = signing.gate();
            if let (Some(key), Some(id)) = (text("x-encr-sskey"), text("x-encr-ssid")) {
                gate.set_session(key, id);
            }
            gate.judge(status, Instant::now())
        };
        if !verdict.accepted {
            log::warn!("a signed request was turned down: status {status:?}");
        }
        if verdict.refresh_key {
            self.renew_key(engine, KeyRequestType::Passive);
        }
        if verdict.start_probing {
            self.probe(engine);
        }
        self.tell_signing();
        verdict.accepted
    }

    /// Tries a signed request now and then until signing works again.
    fn probe(self: &Arc<Self>, engine: &Arc<Engine>) {
        let (client, engine) = (self.clone(), engine.clone());
        tokio::spawn(async move {
            let degraded = || {
                let signing = engine.signing();
                client.is_current(&engine)
                    && signing.is_some_and(|signing| signing.gate().health() == Health::Auto)
            };
            let mut interval = PROBE_FIRST;
            loop {
                sleep(interval).await;
                if !degraded() {
                    return;
                }
                let params = Params::default().with("deviceId", &*engine.device.identity.device_id);
                let request = Request::new("/api/sniff/health", params).routed(Route::Signed);
                // Its headers bring the state back; the answer itself says nothing.
                if client.round_trip(&engine, &request, None).await.is_err() {
                    interval = (interval * 2).min(PROBE_LAST);
                }
                if !degraded() {
                    return;
                }
            }
        });
    }

    /// The headers in the order the service's own client sends them. `reason`
    /// is why the request is not signed.
    fn headers(
        &self,
        engine: &Engine,
        request: &Request,
        jar: Option<&Jar>,
        target: &str,
        reason: Option<&'static str>,
    ) -> Result<HeaderMap> {
        let version = &engine.version;
        // The version of the configuration snapshot is that of having none.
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
        Ok(headers)
    }

    /// The cookies kept here, unless `epoch` is over or they are for another
    /// device by now.
    pub fn cookies_of(&self, engine: &Engine, epoch: Option<u64>, target: &str) -> Result<String> {
        // Compared under the same lock: whoever signs in next is not to be
        // the one who asks.
        let state = self.state();
        if epoch.is_some_and(|epoch| epoch != state.epoch) {
            let detail = "somebody else is signed in by now";
            return Err(Error::new(ErrorKind::SignedOut, detail));
        }
        if !Arc::ptr_eq(&state.device, &engine.device) {
            let detail = "the device is another one by now";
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

    /// The device as unsigned requests describe it in their body.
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
            "the device or the session has characters a header cannot carry",
        )
    })
}

/// The body of an answer whose status is that of success.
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

/// Without the address, which is of no use to a reader.
pub fn describe(error: &reqwest::Error) -> &'static str {
    if error.is_timeout() {
        "timed out"
    } else if error.is_connect() {
        "cannot connect"
    } else {
        "the connection broke"
    }
}
