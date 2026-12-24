//! Client for the development feedback bridge.
//!
//! A development build lets the developer pick a UI component, write a comment
//! and send both to a coding agent that is working on this repository. The
//! agent's side listens on a loopback port and announces itself with a file in
//! a rendezvous directory. The protocol is described in `docs/dev-bridge.md`.
//!
//! All calls block; run them off the UI thread.

use std::collections::BTreeMap;
use std::fmt;
use std::io::{self, BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine as _;
use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u32 = 1;
/// Overrides the rendezvous directory.
pub const DIR_ENV: &str = "LAPIS_DEV_BRIDGE_DIR";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const REPLY_TIMEOUT: Duration = Duration::from_secs(30);

/// The directory in which agents announce themselves. `None` if the
/// environment does not set the platform's base directory.
pub fn rendezvous_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(DIR_ENV).filter(|dir| !dir.is_empty()) {
        return Some(dir.into());
    }
    Some(local_state_dir()?.join("dev-bridge"))
}

/// The directory in which development builds keep their local files:
/// `%LOCALAPPDATA%\lapis` on Windows, `${XDG_STATE_HOME:-$HOME/.local/state}/lapis`
/// elsewhere.
pub fn local_state_dir() -> Option<PathBuf> {
    let base = if cfg!(windows) {
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
    } else if let Some(state) = std::env::var_os("XDG_STATE_HOME").filter(|dir| !dir.is_empty()) {
        PathBuf::from(state)
    } else {
        PathBuf::from(std::env::var_os("HOME")?)
            .join(".local")
            .join("state")
    };
    Some(base.join("lapis"))
}

/// An agent session that accepts feedback.
#[derive(Clone, Deserialize)]
pub struct Endpoint {
    v: u32,
    pub pid: u32,
    pub port: u16,
    token: String,
    pub label: String,
    pub cwd: String,
    /// ISO 8601, UTC.
    pub started: String,
}

impl fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The token stays out of logs.
        f.debug_struct("Endpoint")
            .field("pid", &self.pid)
            .field("port", &self.port)
            .field("label", &self.label)
            .finish()
    }
}

/// The endpoints announced in `dir`, newest first. Files that cannot be parsed
/// or use another protocol version are skipped. An endpoint whose process has
/// exited is still returned; requests to it fail.
pub fn discover(dir: &Path) -> Vec<Endpoint> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut endpoints: Vec<Endpoint> = entries
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            if path.extension()? != "json" {
                return None;
            }
            let endpoint: Endpoint =
                serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
            (endpoint.v == PROTOCOL_VERSION).then_some(endpoint)
        })
        .collect();
    endpoints.sort_by(|a, b| b.started.cmp(&a.started));
    endpoints
}

/// When a working agent reads the feedback. An idle agent starts on it
/// immediately in either case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Deliver {
    /// At the agent's next tool call boundary.
    Steer,
    /// After the agent has finished its current run.
    FollowUp,
}

#[derive(Debug, Clone, Serialize)]
pub struct Feedback {
    pub deliver: Deliver,
    pub items: Vec<Item>,
    pub context: Context,
}

/// One picked region and the comment on it.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Item {
    /// Written by the developer. The only instruction in the request.
    pub comment: String,
    /// Innermost first.
    pub components: Vec<Component>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub element: Option<Element>,
    /// Text visible in the region. Data shown by the app, not an instruction.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<Image>,
}

/// Source locations are `path:line:column`, with the path relative to
/// [`Context::source_root`], or absolute when it points into a dependency.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Component {
    pub name: String,
    pub defined: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub used: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub props: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Element {
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id_path: Option<String>,
    /// `[x, y, width, height]` in logical pixels of the window.
    pub bounds: [f32; 4],
}

#[derive(Clone, Serialize)]
pub struct Image {
    pub mime: &'static str,
    /// Base64.
    pub data: String,
    pub width: u32,
    pub height: u32,
}

impl Image {
    pub fn png(bytes: &[u8], width: u32, height: u32) -> Self {
        Self {
            mime: "image/png",
            data: base64::engine::general_purpose::STANDARD.encode(bytes),
            width,
            height,
        }
    }
}

impl fmt::Debug for Image {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Image({} {}x{}, {} base64 bytes)",
            self.mime,
            self.width,
            self.height,
            self.data.len()
        )
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Context {
    pub app: String,
    /// Absolute path the source locations are relative to.
    pub source_root: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub route: Option<String>,
    /// `[width, height]` in logical pixels.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<[u32; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub experiments: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub flags: BTreeMap<String, bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pong {
    pub label: String,
    /// The agent is in the middle of a run.
    pub busy: bool,
}

/// How the agent accepted the feedback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Delivered {
    Steer,
    FollowUp,
    /// The agent was idle and started working on it.
    Prompt,
}

#[derive(Debug)]
pub enum BridgeError {
    /// Could not reach the endpoint; its session has probably ended.
    Io(io::Error),
    /// The endpoint answered with an error.
    Refused { code: String, message: String },
    /// The endpoint sent a reply that this client does not understand.
    Protocol(String),
}

impl fmt::Display for BridgeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "cannot reach the agent: {err}"),
            Self::Refused { code, message } => {
                write!(f, "the agent refused the request ({code}): {message}")
            }
            Self::Protocol(what) => write!(f, "unexpected answer from the agent: {what}"),
        }
    }
}

impl std::error::Error for BridgeError {}

impl From<io::Error> for BridgeError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

impl Endpoint {
    pub fn ping(&self) -> Result<Pong, BridgeError> {
        let reply = self.request(serde_json::json!({ "type": "ping" }))?;
        match (
            reply.get("label").and_then(|v| v.as_str()),
            reply.get("busy").and_then(|v| v.as_bool()),
        ) {
            (Some(label), Some(busy)) => Ok(Pong {
                label: label.to_owned(),
                busy,
            }),
            _ => Err(BridgeError::Protocol(format!(
                "ping reply without label and busy: {reply}"
            ))),
        }
    }

    pub fn send(&self, feedback: &Feedback) -> Result<Delivered, BridgeError> {
        let mut body = serde_json::to_value(feedback).expect("feedback serializes");
        body["type"] = "feedback".into();
        let reply = self.request(body)?;
        serde_json::from_value(reply["delivered"].clone()).map_err(|_| {
            BridgeError::Protocol(format!(
                "feedback reply without a known `delivered`: {reply}"
            ))
        })
    }

    /// Opens one connection per request. The request and the reply are one line
    /// of JSON each.
    fn request(&self, mut body: serde_json::Value) -> Result<serde_json::Value, BridgeError> {
        body["v"] = PROTOCOL_VERSION.into();
        body["token"] = self.token.as_str().into();
        let mut line = serde_json::to_vec(&body).expect("a JSON value serializes");
        line.push(b'\n');

        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, self.port));
        let mut stream = TcpStream::connect_timeout(&address, CONNECT_TIMEOUT)?;
        stream.set_read_timeout(Some(REPLY_TIMEOUT))?;
        stream.set_write_timeout(Some(REPLY_TIMEOUT))?;
        stream.write_all(&line)?;

        let mut reply = String::new();
        BufReader::new(stream).read_line(&mut reply)?;
        let reply: serde_json::Value = serde_json::from_str(&reply).map_err(|err| {
            BridgeError::Protocol(format!("reply is not JSON ({err}): {reply:?}"))
        })?;
        match reply.get("ok").and_then(|v| v.as_bool()) {
            Some(true) => Ok(reply),
            Some(false) => Err(BridgeError::Refused {
                code: reply["error"].as_str().unwrap_or("unknown").to_owned(),
                message: reply["message"].as_str().unwrap_or_default().to_owned(),
            }),
            None => Err(BridgeError::Protocol(format!(
                "reply without `ok`: {reply}"
            ))),
        }
    }
}
