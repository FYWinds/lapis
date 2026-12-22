use cpal::{
    BufferSize, ErrorKind, HostId, OutputCallbackInfo, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};

use super::{Device, DeviceId, Host, MakeRenderer, OutputError, Stream, endpoints::Endpoints};

/// The sound outputs of this computer, shared with other programs.
pub(crate) struct SystemHost {
    endpoints: Endpoints,
}

impl SystemHost {
    pub fn new() -> Result<Self, OutputError> {
        let endpoints = Endpoints::new().map_err(|error| failure(&error))?;
        Ok(Self { endpoints })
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
            // Changes are still noticed when the stream breaks.
            log::warn!("no word of changes to the outputs: {error}");
        }
    }

    fn open(
        &mut self,
        device: &DeviceId,
        renderer: MakeRenderer<'_>,
        lost: Box<dyn Fn() + Send>,
    ) -> Result<Box<dyn Stream>, OutputError> {
        // By its id even for the default device: cpal would reroute that one on
        // its own terms, and which device to play on is up to the engine.
        let id = cpal::DeviceId::new(HostId::Wasapi, &*device.0);
        let device = cpal::default_host()
            .device_by_id(&id)
            .ok_or_else(|| OutputError("it is not there".into()))?;
        let format = device
            .default_output_config()
            .map_err(|error| failure(&error))?;
        let config = StreamConfig {
            channels: format.channels(),
            sample_rate: format.sample_rate(),
            // Rides out a busy moment of the system; the clock accounts for it.
            buffer_size: BufferSize::Fixed(format.sample_rate() / 20),
        };
        let channels = usize::from(config.channels);

        let mut renderer = renderer(config.sample_rate);
        let mut whole = None;
        let render = move |out: &mut [f32], info: &OutputCallbackInfo| {
            // The first time all of the buffer is free. When it is again, the
            // device has played everything it had.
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
            // It plays, but a busy computer may interrupt it.
            ErrorKind::RealtimeDenied => log::warn!("no priority for the sound: {error}"),
            _ => {
                log::warn!("the output broke: {error}");
                lost();
            }
        };
        let stream = device
            .build_output_stream(config, render, failed, None)
            .map_err(|error| failure(&error))?;
        stream.play().map_err(|error| failure(&error))?;
        Ok(Box::new(stream))
    }
}

impl Stream for cpal::Stream {}
