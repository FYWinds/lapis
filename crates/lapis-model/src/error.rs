use std::{fmt, sync::Arc};

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Why something could not be had, as far as the interface has to tell cases
/// apart. `detail` is for logs and the "copy details" action, not for reading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub kind: ErrorKind,
    pub detail: Arc<str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    /// The service cannot be reached.
    Offline,
    /// It was reached and did not give a usable answer; trying again may help.
    Server,
    /// Needs an account, or the sign-in is no longer valid.
    SignedOut,
    /// Exists, but not for this account.
    Denied,
    /// Deleted, or never existed.
    NotFound,
    /// The address no longer works; a new one may.
    Expired,
    /// The service wants a human check first.
    Verification,
    /// This client does not understand the answer.
    Protocol,
    /// Something on this machine could not be read or written.
    Storage,
}

impl Error {
    pub fn new(kind: ErrorKind, detail: impl Into<Arc<str>>) -> Self {
        Self {
            kind,
            detail: detail.into(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}", self.kind, self.detail)
    }
}

impl std::error::Error for Error {}
