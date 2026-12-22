use std::{fmt, sync::Arc};

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Why something could not be had or done, as far as the interface has to tell
/// cases apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub kind: ErrorKind,
    /// For logs and the "copy details" action, not for reading.
    pub detail: Arc<str>,
    /// What the service wants the user to be told. It knows more about the case
    /// than `kind` does, so it goes before words of one's own.
    pub notice: Option<Arc<str>>,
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
    /// The service wants a phone number on the account first.
    PhoneNeeded,
    /// It is there already.
    Duplicate,
    /// No more of this for the account: it follows too many people, the cloud
    /// drive is full, the downloads of the month are used up.
    Limit,
    /// It was changed elsewhere meanwhile, and the change asked for was made for
    /// how it was before.
    Outdated,
    /// The service understood and will not do it. Trying again does not help.
    Refused,
    /// Not a kind of file that is taken.
    Unsupported,
    /// A larger file than is taken.
    TooLarge,
    /// This client does not understand the answer.
    Protocol,
    /// Something on this machine could not be read or written.
    Storage,
    /// There is nothing to play sound on.
    NoOutput,
    /// The program is about to end, and the answer does not come any more.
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

    /// There is no such thing, at least not for this account. What was kept of
    /// it is of no use either.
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
