//! Wire contract between the lapis client and a sign backend.
//!
//! A backend is either a remote service (one HTTP path per operation) or an
//! in-process module (one C entry point taking an operation code). Both take and
//! return the same bytes: JSON for every message except the output of
//! [`Op::SealRequest`], which is the request body text itself.
//!
//! The client treats `key_blob` and `ctx` as opaque: it stores them and hands
//! them back unchanged.

use serde::{Deserialize, Serialize};

/// Version of this contract, reported by [`Describe::api`].
pub const API_VERSION: u32 = 2;

/// Version of the in-process module's C interface.
pub const ABI_VERSION: u32 = 1;

/// Name of the header carrying the remote service's access token.
pub const TOKEN_HEADER: &str = "authorization";

/// Scheme prefix of [`TOKEN_HEADER`]'s value.
pub const TOKEN_SCHEME: &str = "Bearer ";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum Op {
    Describe = 1,
    KeyRequest = 2,
    OpenKeyResponse = 3,
    SealRequest = 4,
}

impl Op {
    pub const ALL: [Op; 4] = [
        Op::Describe,
        Op::KeyRequest,
        Op::OpenKeyResponse,
        Op::SealRequest,
    ];

    pub const fn code(self) -> u32 {
        self as u32
    }

    pub fn from_code(code: u32) -> Option<Op> {
        Op::ALL.into_iter().find(|op| op.code() == code)
    }

    /// Whether it is given anything to work on. The remote service takes a
    /// `POST` then, and a `GET` otherwise.
    pub const fn takes_input(self) -> bool {
        !matches!(self, Op::Describe)
    }

    /// Path on the remote service.
    pub const fn path(self) -> &'static str {
        match self {
            Op::Describe => "/v1/describe",
            Op::KeyRequest => "/v1/key-request",
            Op::OpenKeyResponse => "/v1/open-key-response",
            Op::SealRequest => "/v1/seal-request",
        }
    }
}

/// Output of [`Op::Describe`]: the protocol version the backend acts as.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Describe {
    pub api: u32,
    /// Revision of the client-side rules this version expects. A client that
    /// does not implement it must not send signed requests.
    pub algo_rev: u32,
    pub platform: String,
    pub appver: String,
    pub user_agent: String,
    pub mconfig_key: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KeyRequestType {
    Active,
    Passive,
}

// Nothing below that holds keys or what a user asks for can be printed: it would
// end up in a log.

/// Input of [`Op::KeyRequest`].
#[derive(Clone, Serialize, Deserialize)]
pub struct KeyRequestIn {
    /// The version the client acts as, from [`Describe::appver`]. The backend
    /// may have moved on to another one since.
    pub appver: String,
    /// The cached key material for this version, if any.
    pub key_blob: Option<String>,
    pub request_type: KeyRequestType,
    pub device_id: String,
    /// Empty when not signed in.
    pub uid: String,
}

/// Output of [`Op::KeyRequest`]: a request for the client to send as an
/// ordinary unsigned request.
#[derive(Clone, Serialize, Deserialize)]
pub struct KeyRequestOut {
    /// Logical path of the endpoint.
    pub path: String,
    /// Business parameters, in sending order.
    pub params: Vec<(String, String)>,
    /// Value to send as this request's check token.
    pub check_token: String,
    /// Hand back to [`Op::OpenKeyResponse`] unchanged.
    pub ctx: String,
}

/// Input of [`Op::OpenKeyResponse`].
#[derive(Clone, Serialize, Deserialize)]
pub struct OpenKeyResponseIn {
    pub ctx: String,
    /// The `data` object of the decrypted response, unchanged.
    pub data: serde_json::Value,
}

/// Output of [`Op::OpenKeyResponse`].
#[derive(Clone, Serialize, Deserialize)]
pub struct OpenKeyResponseOut {
    /// Key material. Store it per device and per `appver`; drop it when
    /// either changes.
    pub key_blob: String,
}

/// A session handed out by the server in response headers.
#[derive(Clone, Serialize, Deserialize)]
pub struct Session {
    pub key: String,
    pub id: String,
}

/// What a request is encrypted with.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SealKey {
    Session(Session),
    /// Until there is a session: standard base64 of 16 random bytes, generated
    /// and reused by the client.
    Spare(String),
}

/// Input of [`Op::SealRequest`]. The output is the request body, as text.
#[derive(Clone, Serialize, Deserialize)]
pub struct SealRequestIn {
    /// The serialized request parameters.
    pub query: String,
    pub key_blob: String,
    pub key: SealKey,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    BadRequest,
    BadSignature,
    BadCiphertext,
    UnsupportedOp,
    Unauthorized,
    Internal,
}

impl ErrorCode {
    /// Status the remote service answers with.
    pub const fn http_status(self) -> u16 {
        match self {
            ErrorCode::BadRequest => 400,
            ErrorCode::Unauthorized => 401,
            ErrorCode::UnsupportedOp => 404,
            ErrorCode::BadSignature | ErrorCode::BadCiphertext => 422,
            ErrorCode::Internal => 500,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorInfo {
    pub code: ErrorCode,
    pub message: String,
}

/// Body of every failed call, on both backends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub error: ErrorInfo,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two sides are built apart, so what one writes the other has to read.
    #[test]
    fn a_request_is_sealed_with_one_key() {
        let input = |key| SealRequestIn {
            query: "a=1".to_owned(),
            key_blob: "blob".to_owned(),
            key,
        };
        let session = Session {
            key: "k".to_owned(),
            id: "i".to_owned(),
        };
        for (key, wire) in [
            (
                SealKey::Session(session),
                r#"{"session":{"key":"k","id":"i"}}"#,
            ),
            (SealKey::Spare("s".to_owned()), r#"{"spare":"s"}"#),
        ] {
            assert_eq!(
                serde_json::to_string(&input(key)).expect("JSON"),
                format!(r#"{{"query":"a=1","key_blob":"blob","key":{wire}}}"#)
            );
        }

        let both = r#"{"query":"a=1","key_blob":"blob",
            "key":{"session":{"key":"k","id":"i"},"spare":"s"}}"#;
        assert!(serde_json::from_str::<SealRequestIn>(both).is_err());
    }
}
