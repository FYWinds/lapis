use std::{pin::Pin, sync::Arc};

use futures_core::Stream;

use crate::{Account, Answer, Artwork, DeviceKind};

/// Signing in and out, and the devices the account is signed in on.
pub trait Accounts: Send + Sync + 'static {
    /// The signed-in account, read from the saved session. `None` without a
    /// saved session.
    fn account(&self) -> Answer<Option<Account>>;

    /// Fetches the account from the service. The membership may have started or
    /// expired since it was last read.
    fn refresh_account(&self) -> Answer<Account>;

    /// Requests a new QR code for signing in.
    fn login_code(&self) -> Answer<LoginCode>;

    /// Checks the progress of a sign-in with this code. Waits for the polling
    /// interval the service asks for, so it can be called in a loop.
    fn login_step(&self, code: &LoginCode) -> Answer<LoginStep>;

    /// Deletes the local session. Also notifies the service if it is reachable,
    /// without waiting for the request to finish.
    fn sign_out(&self) -> Answer<()>;

    /// Yields an event whenever the session ends without the user signing out.
    /// An event that has not been received yet is kept for the next listener.
    /// Supports one listener at a time. The stream ends when the backend is
    /// dropped.
    fn session_ends(&self) -> SessionEnds;

    fn devices(&self) -> Answer<Devices>;

    /// Signs another device out. The service may require an SMS verification
    /// code first, which this client does not support; the call then fails with
    /// [`Verification`](crate::ErrorKind::Verification).
    fn remove_device(&self, device: &DeviceKey) -> Answer<()>;
}

/// See [`Accounts::session_ends`].
pub type SessionEnds = Pin<Box<dyn Stream<Item = SessionEnd> + Send>>;

/// A single QR code sign-in attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginCode {
    pub key: Arc<str>,
    /// The text encoded in the QR code.
    pub content: Arc<str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginStep {
    Waiting,
    /// The code was scanned and is waiting for confirmation on the phone. The
    /// service already returns the name and avatar at this point.
    Scanned {
        name: Arc<str>,
        avatar: Artwork,
    },
    Done(Account),
    /// Expired, or rejected on the phone. The service does not distinguish the
    /// two.
    Expired,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionEnd {
    pub cause: SessionEndCause,
    /// Text from the service explaining why the session ended, if any.
    pub title: Option<Arc<str>>,
    pub message: Option<Arc<str>>,
    /// The service asks for the queue to be cleared as well.
    pub clear_queue: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum SessionEndCause {
    /// The service signed this device out, either because the device limit was
    /// exceeded or because another device removed it.
    Removed,
    /// The session was created with a different device identity than the current
    /// one.
    OtherDevice,
    /// The service no longer accepts the session and gives no reason.
    #[default]
    Unknown,
}

/// The devices the account is signed in on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Devices {
    pub list: Vec<Device>,
    /// Signing in on one more device signs out the one that has been idle the
    /// longest.
    pub limit: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub key: DeviceKey,
    pub name: Arc<str>,
    pub kind: DeviceKind,
    pub place: Option<Arc<str>>,
    pub last_active: Option<i64>,
    /// The sign-in method, as worded by the service.
    pub signed_in_by: Option<Arc<str>>,
    /// Whether this is the device the client is running on.
    pub current: bool,
}

/// The service's identifier for a device.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DeviceKey(pub Arc<str>);
