//! Client of the development feedback bridge.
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

/// Where agents announce themselves. `None` when the platform's base
/// directory is not set in the environment.
pub fn rendezvous_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(DIR_ENV).filter(|dir| !dir.is_empty()) {
        return Some(dir.into());
    }
    Some(local_state_dir()?.join("dev-bridge"))
}

/// The directory development builds keep their local files under:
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

/// The endpoints announced in `dir`, newest first. Files that do not parse or
/// speak another protocol version are skipped; an endpoint whose process is
/// gone is only noticed when it is used.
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

/// When the agent reads the feedback while it is working. An idle agent starts
/// on it at once either way.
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
    /// The developer's words. The only instruction in the request.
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

/// How the agent took the feedback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Delivered {
    Steer,
    FollowUp,
    /// The agent was idle and started on it.
    Prompt,
}

#[derive(Debug)]
pub enum BridgeError {
    /// Could not reach the endpoint; its session has probably ended.
    Io(io::Error),
    /// The endpoint answered with an error.
    Refused { code: String, message: String },
    /// The endpoint answered something this client does not understand.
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

    /// One request per connection: a JSON line out, a JSON line back.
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread::JoinHandle;

    /// Accepts one connection, answers `reply`, and hands back the request.
    fn serve_once(reply: &'static str) -> (Endpoint, JoinHandle<serde_json::Value>) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let endpoint = endpoint(listener.local_addr().unwrap().port());
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut request = String::new();
            BufReader::new(&stream).read_line(&mut request).unwrap();
            (&stream).write_all(reply.as_bytes()).unwrap();
            serde_json::from_str(&request).unwrap()
        });
        (endpoint, server)
    }

    fn endpoint(port: u16) -> Endpoint {
        serde_json::from_value(serde_json::json!({
            "v": 1, "pid": 7, "port": port, "token": "00112233445566778899aabbccddeeff",
            "label": "agent", "cwd": "/work", "started": "2026-12-18T09:00:00Z"
        }))
        .unwrap()
    }

    fn feedback() -> Feedback {
        Feedback {
            deliver: Deliver::FollowUp,
            items: vec![Item {
                comment: "间距太大".into(),
                components: vec![Component {
                    name: "TrackRow".into(),
                    defined: "crates/lapis-ui/src/track_row.rs:41:5".into(),
                    used: None,
                    props: Some("index=3".into()),
                }],
                image: Some(Image::png(&[1, 2, 3], 4, 5)),
                ..Item::default()
            }],
            context: Context {
                app: "lapis 0.1.0 (devtools)".into(),
                source_root: "/work/lapis".into(),
                ..Context::default()
            },
        }
    }

    #[test]
    fn ping_carries_version_and_token_and_reads_the_state() {
        let (endpoint, server) =
            serve_once("{\"ok\":true,\"label\":\"agent · project\",\"busy\":true}\n");
        assert_eq!(
            endpoint.ping().unwrap(),
            Pong {
                label: "agent · project".into(),
                busy: true
            }
        );
        assert_eq!(
            server.join().unwrap(),
            serde_json::json!({ "v": 1, "token": "00112233445566778899aabbccddeeff", "type": "ping" })
        );
    }

    #[test]
    fn feedback_goes_out_in_the_wire_shape_without_absent_fields() {
        let (endpoint, server) = serve_once("{\"ok\":true,\"delivered\":\"prompt\"}\n");
        assert_eq!(endpoint.send(&feedback()).unwrap(), Delivered::Prompt);
        assert_eq!(
            server.join().unwrap(),
            serde_json::json!({
                "v": 1,
                "token": "00112233445566778899aabbccddeeff",
                "type": "feedback",
                "deliver": "follow_up",
                "items": [{
                    "comment": "间距太大",
                    "components": [{
                        "name": "TrackRow",
                        "defined": "crates/lapis-ui/src/track_row.rs:41:5",
                        "props": "index=3"
                    }],
                    "image": { "mime": "image/png", "data": "AQID", "width": 4, "height": 5 }
                }],
                "context": { "app": "lapis 0.1.0 (devtools)", "source_root": "/work/lapis" }
            })
        );
    }

    #[test]
    fn an_error_answer_becomes_refused() {
        let (endpoint, server) =
            serve_once("{\"ok\":false,\"error\":\"unauthorized\",\"message\":\"bad token\"}\n");
        match endpoint.send(&feedback()) {
            Err(BridgeError::Refused { code, message }) => {
                assert_eq!(
                    (code.as_str(), message.as_str()),
                    ("unauthorized", "bad token")
                );
            }
            other => panic!("expected Refused, got {other:?}"),
        }
        server.join().unwrap();
    }

    #[test]
    fn an_answer_that_is_not_the_protocol_is_reported_as_such() {
        let (endpoint, server) = serve_once("HTTP/1.1 400 Bad Request\n");
        assert!(matches!(endpoint.ping(), Err(BridgeError::Protocol(_))));
        server.join().unwrap();

        let (endpoint, server) = serve_once("{\"ok\":true,\"delivered\":\"teleported\"}\n");
        assert!(matches!(
            endpoint.send(&feedback()),
            Err(BridgeError::Protocol(_))
        ));
        server.join().unwrap();
    }

    #[test]
    fn an_endpoint_whose_session_ended_is_an_io_error() {
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        assert!(matches!(endpoint(port).ping(), Err(BridgeError::Io(_))));
    }

    #[test]
    fn discover_skips_what_it_cannot_use_and_puts_the_newest_first() {
        let dir = std::env::temp_dir().join(format!("lapis-dev-bridge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = |name: &str, v: u32, started: &str| {
            let text = format!(
                r#"{{"v":{v},"pid":1,"port":9,"token":"t","label":"{name}","cwd":"c","started":"{started}"}}"#
            );
            std::fs::write(dir.join(name), text).unwrap();
        };
        file("100.json", 1, "2026-12-18T08:00:00Z");
        file("200.json", 1, "2026-12-18T09:30:00Z");
        file("300.json", 2, "2026-12-18T10:00:00Z");
        file("400.json.tmp", 1, "2026-12-18T11:00:00Z");
        std::fs::write(dir.join("500.json"), "{ half written").unwrap();

        let labels: Vec<_> = discover(&dir).into_iter().map(|e| e.label).collect();
        assert_eq!(labels, ["200.json", "100.json"]);
        assert!(discover(&dir.join("missing")).is_empty());
    }
}
