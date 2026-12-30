use cpal::{
    BufferSize, ErrorKind, HostId, OutputCallbackInfo, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};

use super::{Device, DeviceId, Host, MakeRenderer, OutputError, Stream, endpoints::Endpoints};
use crate::{
    Listener,
    programs::{SystemListener, set_own_ducking},
};

/// The audio outputs of this computer, shared with other programs.
pub(crate) struct SystemHost {
    endpoints: Endpoints,
    /// `None` until it is set, which leaves the default of the system.
    has_own_ducking: Option<bool>,
}

impl SystemHost {
    pub fn new() -> Result<Self, OutputError> {
        let endpoints = Endpoints::new().map_err(|error| failure(&error))?;
        Ok(Self {
            endpoints,
            has_own_ducking: None,
        })
    }
}

fn failure(error: &dyn std::error::Error) -> OutputError {
    OutputError(error.to_string().into())
}

impl Host for SystemHost {
    fn devices(&mut self) -> Result<Vec<Device>, OutputError> {
        self.endpoints.list().map_err(|error| failure(&error))
    }

    fn watch(&mut self, changed: Box<dyn Fn() + Send + Sync>) {
        if let Err(error) = self.endpoints.watch(changed) {
            // Changes are still noticed when the stream fails.
            log::warn!("cannot watch for changes of the output devices: {error}");
        }
    }

    fn open(
        &mut self,
        device: &DeviceId,
        renderer: MakeRenderer<'_>,
        lost: Box<dyn Fn() + Send>,
    ) -> Result<Box<dyn Stream>, OutputError> {
        // The default device is also opened by its id. Otherwise cpal would
        // switch devices on its own, but the engine decides which one to use.
        let id = cpal::DeviceId::new(HostId::Wasapi, &*device.0);
        let place = device;
        let device = cpal::default_host()
            .device_by_id(&id)
            .ok_or_else(|| OutputError("the device was not found".into()))?;
        let format = device
            .default_output_config()
            .map_err(|error| failure(&error))?;
        let config = StreamConfig {
            channels: format.channels(),
            sample_rate: format.sample_rate(),
            // Long enough to survive short load spikes. The clock takes this
            // latency into account.
            buffer_size: BufferSize::Fixed(format.sample_rate() / 20),
        };
        let channels = usize::from(config.channels);

        let mut renderer = renderer(config.sample_rate);
        let mut whole = None;
        let render = move |out: &mut [f32], info: &OutputCallbackInfo| {
            // On the first call, the whole buffer is free. If that happens
            // again, the device has run out of samples.
            if whole.is_some_and(|whole| out.len() >= whole) {
                renderer.count_underrun();
            }
            whole.get_or_insert(out.len());
            let time = info.timestamp();
            let latency = time.playback.saturating_duration_since(time.callback);
            renderer.render(out, channels, latency);
        };
        let failed = move |error: cpal::Error| match error.kind() {
            ErrorKind::Xrun | ErrorKind::DeviceChanged => {}
            // Playback works, but high system load may interrupt it.
            ErrorKind::RealtimeDenied => log::warn!("no priority for the audio thread: {error}"),
            _ => {
                log::warn!("the output stream failed: {error}");
                lost();
            }
        };
        let stream = device
            .build_output_stream(config, render, failed, None)
            .map_err(|error| failure(&error))?;
        if let Some(is_own) = self.has_own_ducking
            && let Err(error) = set_own_ducking(place, is_own)
        {
            log::warn!("cannot change what Windows does during calls: {error}");
        }
        stream.play().map_err(|error| failure(&error))?;
        Ok(Box::new(stream))
    }

    fn listener(&mut self, changed: Box<dyn Fn() + Send + Sync>) -> Option<Box<dyn Listener>> {
        match SystemListener::new(changed) {
            Ok(listener) => Some(Box::new(listener)),
            Err(error) => {
                log::warn!("cannot listen to other programs: {error}");
                None
            }
        }
    }

    fn set_own_ducking(&mut self, is_own: bool) {
        self.has_own_ducking = Some(is_own);
    }
}

impl Stream for cpal::Stream {}
