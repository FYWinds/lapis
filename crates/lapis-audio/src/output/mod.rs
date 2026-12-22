//! Where the samples go.

mod endpoints;
mod system;

use std::sync::Arc;

pub(crate) use self::system::SystemHost;
use crate::Renderer;

/// Names one output for good: the same device has the same one the next time.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DeviceId(pub Arc<str>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub id: DeviceId,
    /// As the system shows it.
    pub name: Arc<str>,
    /// The one the system plays on when nobody chose another.
    pub is_default: bool,
}

/// Why an output could not be opened.
#[derive(Debug, Clone, thiserror::Error)]
#[error("cannot open the output device: {0}")]
pub struct OutputError(pub Arc<str>);

/// Makes the renderer for an output with this sample rate.
pub type MakeRenderer<'a> = Box<dyn FnOnce(u32) -> Renderer + 'a>;

/// The outputs of a system. The engine has the real ones built in; others are
/// for running it without a sound card.
///
/// Lives on the engine's thread and is only called from there.
pub trait Host {
    /// The outputs that can be played on right now.
    fn devices(&mut self) -> Result<Vec<Device>, OutputError>;

    /// `changed` is to be called, from any thread, whenever `devices` may give
    /// another answer.
    fn watch(&mut self, changed: Box<dyn Fn() + Send + Sync>);

    /// Plays what the renderer makes, until the result is dropped.
    ///
    /// `lost` is to be called when that is no longer possible: the device is
    /// gone, or works differently now.
    fn open(
        &mut self,
        device: &DeviceId,
        renderer: MakeRenderer<'_>,
        lost: Box<dyn Fn() + Send>,
    ) -> Result<Box<dyn Stream>, OutputError>;
}

/// An open output. Dropping it closes it.
pub trait Stream {}
