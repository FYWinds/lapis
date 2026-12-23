//! Calls the signing service, which is either a library loaded into this
//! process or a server. Both use the same messages.

use std::{
    fmt,
    net::IpAddr,
    path::{Path, PathBuf},
    ptr, slice,
    time::Duration,
};

use bytes::Bytes;
use lapis_signer_api::{
    ABI_VERSION, API_VERSION, Describe, ErrorBody, ErrorCode, KeyRequestIn, KeyRequestOut, Op,
    OpenKeyResponseIn, OpenKeyResponseOut, SealRequestIn, TOKEN_HEADER, TOKEN_SCHEME,
};
use libloading::os::windows::{
    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, Library,
};
use reqwest::{
    StatusCode, Url,
    header::{CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue},
};
use serde::{Serialize, de::DeserializeOwned};
use tokio::task::block_in_place;

use crate::signing::{SignerKind, SigningTrouble};

/// Revisions of the client-side signing rules that this crate implements.
const KNOWN_REVISIONS: &[u32] = &[1];
const PLATFORM: &str = "pc";

/// Timeouts for the signing server.
#[derive(Clone, Copy)]
pub struct Patience {
    /// For [`Op::Describe`].
    pub describe: Duration,
    /// For all other operations. A request waits for them.
    pub call: Duration,
}

/// Where to find a signing service. Without one, all requests are sent
/// unsigned, which the server accepts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SignerConfig {
    /// Absolute path of a signing library. If this is not set,
    /// `ext/lapis_sign.dll` in the data directory is used if it exists.
    pub library: Option<PathBuf>,
    /// Used when no library can be loaded.
    pub server: Option<SignServer>,
}

impl SignerConfig {
    /// Whether there is a library or server to connect to.
    pub fn is_set(&self, data_dir: &Path) -> bool {
        self.library.is_some() || self.server.is_some() || bundled(data_dir).is_file()
    }
}

fn bundled(data_dir: &Path) -> PathBuf {
    data_dir.join("ext").join("lapis_sign.dll")
}

#[derive(Clone, PartialEq, Eq)]
pub struct SignServer {
    /// Must be `https`, or `http` on this machine, because the content to sign
    /// is sent in readable form.
    pub url: String,
    pub token: String,
}

impl fmt::Debug for SignServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignServer")
            .field("url", &self.url)
            .finish_non_exhaustive()
    }
}

pub enum Signer {
    Library(Module),
    Server(Remote),
}

/// Why a call to the signing service failed. Never contains the input.
#[derive(Debug)]
pub struct SignError {
    text: String,
    /// The error code returned by the signing service.
    code: Option<ErrorCode>,
}

impl fmt::Display for SignError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl SignError {
    fn new(error: impl fmt::Display) -> Self {
        Self {
            text: error.to_string(),
            code: None,
        }
    }

    /// Returns `otherwise` unless the service gave a specific reason.
    fn trouble(&self, otherwise: SigningTrouble) -> SigningTrouble {
        match self.code {
            Some(ErrorCode::Unauthorized) => SigningTrouble::WrongToken,
            _ => otherwise,
        }
    }
}

impl Signer {
    /// Picks a library or server and asks which client version it emulates.
    /// Returns `None` if none is configured.
    pub async fn connect(
        config: &SignerConfig,
        data_dir: &Path,
        patience: Patience,
    ) -> Result<Option<(Self, Describe)>, SigningTrouble> {
        let picked = block_in_place(|| Self::pick(config, data_dir, patience))?;
        let Some(signer) = picked else {
            return Ok(None);
        };
        let describe: Describe = match signer.ask(Op::Describe, Bytes::new()).await {
            Ok(describe) => describe,
            Err(error) => {
                log::warn!("the signing service does not respond: {error}");
                return Err(error.trouble(match signer {
                    Self::Library(_) => SigningTrouble::Unsuitable,
                    Self::Server(_) => SigningTrouble::Unreachable,
                }));
            }
        };
        let known = describe.api == API_VERSION
            && describe.platform == PLATFORM
            && KNOWN_REVISIONS.contains(&describe.algo_rev);
        if !known {
            log::warn!(
                "the signing service is incompatible (api {}, platform {}, revision {})",
                describe.api,
                describe.platform,
                describe.algo_rev
            );
            return Err(SigningTrouble::Unsuitable);
        }
        Ok(Some((signer, describe)))
    }

    pub fn kind(&self) -> SignerKind {
        match self {
            Self::Library(_) => SignerKind::Library,
            Self::Server(_) => SignerKind::Server,
        }
    }

    /// Blocks on disk access.
    fn pick(
        config: &SignerConfig,
        data_dir: &Path,
        patience: Patience,
    ) -> Result<Option<Self>, SigningTrouble> {
        let bundled = Some(bundled(data_dir)).filter(|path| path.is_file());
        for path in config.library.iter().chain(&bundled) {
            match Module::load(path) {
                Ok(module) => return Ok(Some(Self::Library(module))),
                Err(error) => log::warn!("the signing library cannot be used: {error}"),
            }
        }
        match &config.server {
            Some(server) => match Remote::new(server, patience) {
                Ok(remote) => Ok(Some(Self::Server(remote))),
                Err(error) => {
                    log::warn!("the signing server cannot be used: {error}");
                    Err(error.trouble(SigningTrouble::Unsuitable))
                }
            },
            None if config.library.is_some() || bundled.is_some() => {
                Err(SigningTrouble::Unsuitable)
            }
            None => Ok(None),
        }
    }

    pub async fn key_request(&self, input: &KeyRequestIn) -> Result<KeyRequestOut, SignError> {
        self.request(Op::KeyRequest, input).await
    }

    async fn request<T: DeserializeOwned>(
        &self,
        op: Op,
        input: &impl Serialize,
    ) -> Result<T, SignError> {
        let input = serde_json::to_vec(input).map_err(SignError::new)?;
        self.ask(op, input.into()).await
    }

    pub async fn open_key_response(
        &self,
        input: &OpenKeyResponseIn,
    ) -> Result<OpenKeyResponseOut, SignError> {
        self.request(Op::OpenKeyResponse, input).await
    }

    /// Returns the body of a signed request. Tries twice, like the official
    /// client.
    pub async fn seal(&self, input: &SealRequestIn) -> Result<String, SignError> {
        let input = Bytes::from(serde_json::to_vec(input).map_err(SignError::new)?);
        let body = match self.call(Op::SealRequest, input.clone()).await {
            Ok(body) => body,
            Err(error) => {
                log::warn!("signing failed, retrying: {error}");
                self.call(Op::SealRequest, input).await?
            }
        };
        match String::from_utf8(body) {
            Ok(body) if !body.is_empty() => Ok(body),
            _ => Err(SignError::new("the signing service returned no body")),
        }
    }

    async fn ask<T: DeserializeOwned>(&self, op: Op, input: Bytes) -> Result<T, SignError> {
        let output = self.call(op, input).await?;
        // The original error would quote the data.
        serde_json::from_slice(&output)
            .map_err(|_| SignError::new("the signing service returned an unexpected answer"))
    }

    async fn call(&self, op: Op, input: Bytes) -> Result<Vec<u8>, SignError> {
        match self {
            Self::Library(module) => module.call(op, &input),
            Self::Server(remote) => remote.call(op, input).await,
        }
    }
}

type AbiFn = unsafe extern "C" fn() -> u32;
type CallFn = unsafe extern "C" fn(u32, *const u8, usize, *mut *mut u8, *mut usize) -> i32;
type FreeFn = unsafe extern "C" fn(*mut u8, usize);

/// Keeps the library loaded while its functions are in use.
pub struct Module {
    call: CallFn,
    free: FreeFn,
    _library: Library,
}

impl Module {
    fn load(path: &Path) -> Result<Self, SignError> {
        if !path.is_absolute() {
            // Windows would search for it.
            return Err(SignError::new("the path is not absolute"));
        }
        let flags = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32;
        // SAFETY: the user installed this library to be run. The signatures are
        // those of interface version `ABI_VERSION`, which is checked before
        // anything else is loaded from it.
        unsafe {
            let library = Library::load_with_flags(path, flags).map_err(SignError::new)?;
            let abi = *library
                .get::<AbiFn>(b"lapis_sign_abi\0")
                .map_err(SignError::new)?;
            let version = abi();
            if version != ABI_VERSION {
                return Err(SignError::new(format!(
                    "unknown interface version {version}"
                )));
            }
            Ok(Self {
                call: *library
                    .get::<CallFn>(b"lapis_sign_call\0")
                    .map_err(SignError::new)?,
                free: *library
                    .get::<FreeFn>(b"lapis_sign_free\0")
                    .map_err(SignError::new)?,
                _library: library,
            })
        }
    }

    fn call(&self, op: Op, input: &[u8]) -> Result<Vec<u8>, SignError> {
        let mut data = ptr::null_mut();
        let mut length = 0;
        // SAFETY: `input` outlives the call. The library returns a buffer that is
        // copied here and freed by the library exactly once. It may be called
        // from any number of threads.
        let (status, output) = unsafe {
            let status = (self.call)(
                op.code(),
                input.as_ptr(),
                input.len(),
                &mut data,
                &mut length,
            );
            let output = if data.is_null() {
                Vec::new()
            } else {
                let output = slice::from_raw_parts(data, length).to_vec();
                (self.free)(data, length);
                output
            };
            (status, output)
        };
        if status == 0 {
            Ok(output)
        } else {
            Err(refusal(&output))
        }
    }
}

pub struct Remote {
    http: reqwest::Client,
    base: Url,
    patience: Patience,
}

impl Remote {
    fn new(server: &SignServer, patience: Patience) -> Result<Self, SignError> {
        let base = Url::parse(&server.url).map_err(SignError::new)?;
        let is_private = match base.scheme() {
            "https" => true,
            "http" => is_loopback(&base),
            _ => false,
        };
        if !is_private {
            return Err(SignError::new("a server on another machine must use https"));
        }
        // A pasted token often ends with a line break.
        let token = server.token.trim();
        let mut token =
            HeaderValue::from_str(&format!("{TOKEN_SCHEME}{token}")).map_err(|_| SignError {
                text: "the token contains characters that are not allowed in a header".to_owned(),
                code: Some(ErrorCode::Unauthorized),
            })?;
        token.set_sensitive(true);
        let mut headers = HeaderMap::new();
        headers.insert(HeaderName::from_static(TOKEN_HEADER), token);
        // This is the user's own server, so a proxy for internet access does
        // not apply. The requests sent to it are also readable.
        let http = reqwest::Client::builder()
            .default_headers(headers)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(SignError::new)?;
        Ok(Self {
            http,
            base,
            patience,
        })
    }

    async fn call(&self, op: Op, input: Bytes) -> Result<Vec<u8>, SignError> {
        let mut url = self.base.clone();
        // Appended, so that the server can be hosted under a subpath.
        url.set_path(&format!(
            "{}{}",
            self.base.path().trim_end_matches('/'),
            op.path()
        ));
        let request = if op.takes_input() {
            self.http
                .post(url)
                .timeout(self.patience.call)
                .header(CONTENT_TYPE, "application/json")
                .body(input)
        } else {
            self.http.get(url).timeout(self.patience.describe)
        };
        let response = request.send().await.map_err(unreachable)?;
        let status = response.status();
        let output = response.bytes().await.map_err(unreachable)?;
        if status.is_success() {
            Ok(output.into())
        } else if let Ok(body) = serde_json::from_slice::<ErrorBody>(&output) {
            Err(describe_refusal(&body))
        } else {
            // A reverse proxy in front of the service has its own error format.
            Err(SignError {
                text: format!("HTTP {}", status.as_u16()),
                code: (status == StatusCode::UNAUTHORIZED).then_some(ErrorCode::Unauthorized),
            })
        }
    }
}

fn is_loopback(url: &Url) -> bool {
    let host = url.host_str().unwrap_or_default();
    let address = host.trim_start_matches('[').trim_end_matches(']');
    host == "localhost" || address.parse().is_ok_and(|ip: IpAddr| ip.is_loopback())
}

fn unreachable(error: reqwest::Error) -> SignError {
    let kind = if error.is_timeout() {
        "timed out"
    } else if error.is_connect() {
        "cannot be reached"
    } else {
        "connection lost"
    };
    SignError::new(kind)
}

fn refusal(output: &[u8]) -> SignError {
    match serde_json::from_slice::<ErrorBody>(output) {
        Ok(body) => describe_refusal(&body),
        Err(_) => SignError::new("failed without an error message"),
    }
}

fn describe_refusal(body: &ErrorBody) -> SignError {
    SignError {
        text: format!("{:?}: {}", body.error.code, body.error.message),
        code: Some(body.error.code),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_leave_the_machine_only_encrypted() {
        let patience = Patience {
            describe: Duration::ZERO,
            call: Duration::ZERO,
        };
        for (url, allowed) in [
            ("https://sign.example/base/", true),
            ("http://127.0.0.1:8787", true),
            ("http://[::1]:8787", true),
            ("http://localhost:8787", true),
            ("http://192.168.1.2:8787", false),
            ("http://localhost.example", false),
            ("http://127.0.0.1.example", false),
            ("ftp://127.0.0.1", false),
        ] {
            let server = SignServer {
                url: url.to_owned(),
                token: "token".to_owned(),
            };
            assert_eq!(Remote::new(&server, patience).is_ok(), allowed, "{url}");
        }
    }
}
