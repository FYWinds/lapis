//! Output devices and streams.

mod endpoints;
mod system;

use std::sync::Arc;

pub(crate) use self::{endpoints::take, system::SystemHost};
use crate::{Listener, Renderer};

/// Permanent identifier of an output. A device always keeps the same one.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DeviceId(pub Arc<str>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub id: DeviceId,
    /// The name shown by the system.
    pub name: Arc<str>,
    /// Whether this is the default device of the system.
    pub is_default: bool,
}

/// Why an output could not be opened.
#[derive(Debug, Clone, thiserror::Error)]
#[error("cannot open the output device: {0}")]
pub struct OutputError(pub Arc<str>);

/// Creates the renderer for an output with this sample rate.
pub type MakeRenderer<'a> = Box<dyn FnOnce(u32) -> Renderer + 'a>;

/// Provides the outputs of a system. The engine has an implementation for the
/// real devices. Others can run it without a sound card.
///
/// Lives on the engine's thread and is only called from there.
pub trait Host {
    /// Returns the outputs that are currently available.
    fn devices(&mut self) -> Result<Vec<Device>, OutputError>;

    /// Must call `changed`, from any thread, whenever the result of `devices`
    /// may have changed.
    fn watch(&mut self, changed: Box<dyn Fn() + Send + Sync>);

    /// Plays the output of the renderer until the returned stream is dropped.
    ///
    /// Must call `lost` when that is no longer possible because the device was
    /// removed or its configuration has changed.
    fn open(
        &mut self,
        device: &DeviceId,
        renderer: MakeRenderer<'_>,
        lost: Box<dyn Fn() + Send>,
    ) -> Result<Box<dyn Stream>, OutputError>;

    /// Returns a listener for the other programs that play sound, or `None` if
    /// that is not supported. It must call `changed`, from any thread, whenever
    /// it has to be polled again.
    fn listener(&mut self, _changed: Box<dyn Fn() + Send + Sync>) -> Option<Box<dyn Listener>> {
        None
    }

    /// Sets whether the volume is lowered here during calls, so that the system
    /// must not do it as well. Applies to outputs that are opened later.
    fn set_own_ducking(&mut self, _is_own: bool) {}
}

/// An open output. Dropping it closes it.
pub trait Stream {}
