//! How what the settings try on this machine and its network turns out.

use std::{
    sync::{Mutex, MutexGuard, PoisonError},
    thread,
    time::Duration,
};

use lapis_model::{Answer, Error, ErrorKind};

/// What becomes of a request that goes through the proxy.
#[cfg_attr(
    not(feature = "devtools"),
    allow(dead_code, reason = "only the development panel has them all")
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Way {
    #[default]
    Open,
    /// Nobody is there.
    Closed,
    /// The proxy wants another login.
    Guarded,
}

impl Way {
    /// Identifier and name of each, for the development panel.
    #[cfg(feature = "devtools")]
    pub const ALL: [(Self, &str, &str); 3] = [
        (Self::Open, "open", "能连上"),
        (Self::Closed, "closed", "连不上"),
        (Self::Guarded, "guarded", "要别的密码"),
    ];
}

#[derive(Default)]
pub struct Trials(Mutex<State>);

#[derive(Default, Clone, Copy)]
struct State {
    way: Way,
    /// The other device cannot be written down.
    keeps_device: bool,
}

impl Trials {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(feature = "devtools")]
    pub fn way(&self) -> Way {
        self.state().way
    }

    #[cfg(feature = "devtools")]
    pub fn set_way(&self, way: Way) {
        self.state().way = way;
    }

    #[cfg(feature = "devtools")]
    pub fn keeps_device(&self) -> bool {
        self.state().keeps_device
    }

    #[cfg_attr(
        not(any(test, feature = "devtools")),
        allow(dead_code, reason = "only the development panel sets it")
    )]
    pub fn set_keeps_device(&self, keeps: bool) {
        self.state().keeps_device = keeps;
    }

    pub fn try_proxy(&self) -> Answer<()> {
        let way = self.state().way;
        Box::pin(blocking::unblock(move || {
            thread::sleep(Duration::from_millis(86));
            let made_up = |kind| Err(Error::new(kind, "made up"));
            match way {
                Way::Open => Ok(()),
                Way::Closed => made_up(ErrorKind::Offline),
                Way::Guarded => made_up(ErrorKind::Denied),
            }
        }))
    }

    /// Whether it can be another device.
    pub fn take_device(&self) -> Result<(), Error> {
        if self.state().keeps_device {
            return Err(Error::new(ErrorKind::Storage, "made up"));
        }
        Ok(())
    }
}
