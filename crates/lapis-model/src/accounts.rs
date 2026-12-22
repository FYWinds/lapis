use std::{pin::Pin, sync::Arc};

use futures_core::Stream;

use crate::{Account, Answer, Artwork, DeviceKind};

/// Signing in and out, and where else the account is signed in.
pub trait Accounts: Send + Sync + 'static {
    /// Who is signed in, from the saved session. `None` without one.
    fn account(&self) -> Answer<Option<Account>>;

    /// The same as the service has it now: a membership can begin and end.
    fn refresh_account(&self) -> Answer<Account>;

    /// A new code to show for signing in.
    fn login_code(&self) -> Answer<LoginCode>;

    /// How signing in with this code is going. Waits as long as the service
    /// wants between two questions, so it can be called in a loop.
    fn login_step(&self, code: &LoginCode) -> Answer<LoginStep>;

    /// Forgets the session here. The service is told if it can be reached, but
    /// this does not wait for that.
    fn sign_out(&self) -> Answer<()>;

    /// The sessions that end without the user signing out. What nobody has heard
    /// of yet waits for the next one to listen; for one listener at a time. Over
    /// when the service is gone.
    fn session_ends(&self) -> SessionEnds;

    fn devices(&self) -> Answer<Devices>;

    /// Signs another device out. The service may want a code from a text
    /// message first, which this client cannot give: then it fails with
    /// [`Verification`](crate::ErrorKind::Verification).
    fn remove_device(&self, device: &DeviceKey) -> Answer<()>;
}

/// See [`Accounts::session_ends`].
pub type SessionEnds = Pin<Box<dyn Stream<Item = SessionEnd> + Send>>;

/// One attempt at signing in with a phone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginCode {
    pub key: Arc<str>,
    /// What the QR code says.
    pub content: Arc<str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginStep {
    Waiting,
    /// Scanned; to be confirmed on the phone. Who it is, as far as it is told
    /// before that.
    Scanned {
        name: Arc<str>,
        avatar: Artwork,
    },
    Done(Account),
    /// Expired or turned down on the phone: the service does not say which.
    Expired,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionEnd {
    pub cause: SessionEndCause,
    /// What the service says about it, if anything.
    pub title: Option<Arc<str>>,
    pub message: Option<Arc<str>>,
    /// It also wants the queue emptied.
    pub clear_queue: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum SessionEndCause {
    /// The service signed this device out: there were too many, or another one
    /// removed it.
    Removed,
    /// It was made on a device with another identity than this one has now.
    OtherDevice,
    /// The service does not accept it any longer and does not say why.
    #[default]
    Unknown,
}

/// Where the account is signed in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Devices {
    pub list: Vec<Device>,
    /// One more than this signs the one out that was idle the longest.
    pub limit: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub key: DeviceKey,
    pub name: Arc<str>,
    pub kind: DeviceKind,
    pub place: Option<Arc<str>>,
    pub last_active: Option<i64>,
    /// How it signed in, as the service words it.
    pub signed_in_by: Option<Arc<str>>,
    /// This one.
    pub current: bool,
}

/// The service's name for a device.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DeviceKey(pub Arc<str>);
