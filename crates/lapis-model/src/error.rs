use std::{fmt, sync::Arc};

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Why a request or operation failed, with as much detail as the interface needs
/// to distinguish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub kind: ErrorKind,
    /// For logs and the "copy details" action, not shown directly.
    pub detail: Arc<str>,
    /// A message from the service for the user. It is more specific than `kind`,
    /// so it takes precedence over our own text.
    pub notice: Option<Arc<str>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    /// The service cannot be reached.
    Offline,
    /// The service was reached but did not return a usable response. A retry may
    /// succeed.
    Server,
    /// Requires an account, or the session is no longer valid.
    SignedOut,
    /// Exists, but is not available to this account.
    Denied,
    /// Deleted, or never existed.
    NotFound,
    /// The URL has expired. A new one may work.
    Expired,
    /// The service requires a CAPTCHA or similar verification first.
    Verification,
    /// The account needs a phone number first.
    PhoneNeeded,
    /// The item already exists.
    Duplicate,
    /// The account has reached a limit, such as the number of followed users,
    /// the cloud drive capacity or the monthly downloads.
    Limit,
    /// The item was changed elsewhere in the meantime, so the requested change
    /// is based on an outdated version.
    Outdated,
    /// The service rejected the request. A retry will not help.
    Refused,
    /// The file type is not supported.
    Unsupported,
    /// The file exceeds the size limit.
    TooLarge,
    /// The client could not parse the response.
    Protocol,
    /// Reading or writing local data failed.
    Storage,
    /// No audio output device is available.
    NoOutput,
    /// The application is shutting down and the request will not complete.
    Closed,
}

impl Error {
    pub fn new(kind: ErrorKind, detail: impl Into<Arc<str>>) -> Self {
        Self {
            kind,
            detail: detail.into(),
            notice: None,
        }
    }

    pub fn with_notice(self, notice: impl Into<Arc<str>>) -> Self {
        Self {
            notice: Some(notice.into()),
            ..self
        }
    }

    /// The item does not exist, or not for this account. Any cached copy of it
    /// is obsolete as well.
    pub fn is_gone(&self) -> bool {
        matches!(self.kind, ErrorKind::NotFound | ErrorKind::Denied)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}", self.kind, self.detail)
    }
}

impl std::error::Error for Error {}
