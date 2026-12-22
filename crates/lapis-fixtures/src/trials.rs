//! How what the settings try on this machine and its network turns out.

use std::{
    sync::{Mutex, MutexGuard, PoisonError},
    thread,
    time::Duration,
};

use lapis_model::{Answer, Error, ErrorKind};

use super::backend::failed;

/// What becomes of a request that goes through the proxy.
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

    pub fn way(&self) -> Way {
        self.state().way
    }

    pub fn set_way(&self, way: Way) {
        self.state().way = way;
    }

    pub fn keeps_device(&self) -> bool {
        self.state().keeps_device
    }

    pub fn set_keeps_device(&self, keeps: bool) {
        self.state().keeps_device = keeps;
    }

    pub fn try_proxy(&self) -> Answer<()> {
        let way = self.state().way;
        Box::pin(blocking::unblock(move || {
            thread::sleep(Duration::from_millis(86));
            match way {
                Way::Open => Ok(()),
                Way::Closed => Err(failed(ErrorKind::Offline)),
                Way::Guarded => Err(failed(ErrorKind::Denied)),
            }
        }))
    }

    /// Whether it can be another device.
    pub fn take_device(&self) -> Result<(), Error> {
        if self.state().keeps_device {
            return Err(failed(ErrorKind::Storage));
        }
        Ok(())
    }
}
