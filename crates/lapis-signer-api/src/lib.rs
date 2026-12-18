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
pub const API_VERSION: u32 = 1;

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

    /// Path on the remote service. `Describe` is a `GET`, the rest are `POST`.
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

/// Input of [`Op::KeyRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyRequestIn {
    /// The cached key material, if any.
    pub key_blob: Option<String>,
    pub request_type: KeyRequestType,
    pub device_id: String,
    /// Empty when not signed in.
    pub uid: String,
}

/// Output of [`Op::KeyRequest`]: a request for the client to send as an
/// ordinary unsigned request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenKeyResponseIn {
    pub ctx: String,
    /// The `data` object of the decrypted response, unchanged.
    pub data: serde_json::Value,
}

/// Output of [`Op::OpenKeyResponse`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenKeyResponseOut {
    /// Key material. Store it per device and per `appver`; drop it when
    /// either changes.
    pub key_blob: String,
}

/// A session handed out by the server in response headers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    pub key: String,
    pub id: String,
}

/// Input of [`Op::SealRequest`]. Exactly one of `session` and `nosession_key`
/// is set. The output is the request body, as text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SealRequestIn {
    /// The serialized request parameters.
    pub query: String,
    pub key_blob: String,
    pub session: Option<Session>,
    /// Standard base64 of 16 random bytes, generated and reused by the client.
    pub nosession_key: Option<String>,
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
