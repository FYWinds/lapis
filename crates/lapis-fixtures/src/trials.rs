//! The results of what the settings try out: the proxy and a new device
//! identity.

use std::{
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use lapis_model::{Answer, Error, ErrorKind};

use super::backend::{failed, take};

/// How a request through the proxy turns out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Way {
    #[default]
    Open,
    /// The proxy cannot be reached.
    Closed,
    /// The proxy requires different credentials.
    Guarded,
}

impl Way {
    /// Each value with its identifier and its label in the development panel.
    pub const ALL: [(Self, &str, &str); 3] = [
        (Self::Open, "open", "连接成功"),
        (Self::Closed, "closed", "无法连接"),
        (Self::Guarded, "guarded", "用户名或密码错误"),
    ];
}

#[derive(Default)]
pub struct Trials(Mutex<State>);

#[derive(Default, Clone, Copy)]
struct State {
    way: Way,
    /// The new device identity cannot be saved.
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
            take(Duration::from_millis(86));
            match way {
                Way::Open => Ok(()),
                Way::Closed => Err(failed(ErrorKind::Offline)),
                Way::Guarded => Err(failed(ErrorKind::Denied)),
            }
        }))
    }

    /// Fails if the device identity cannot be changed.
    pub fn take_device(&self) -> Result<(), Error> {
        if self.state().keeps_device {
            return Err(failed(ErrorKind::Storage));
        }
        Ok(())
    }
}
