//! Decodes HE-AAC with the decoder that is built into Windows, because
//! symphonia only decodes the AAC-LC core.
//!
//! Windows editions without media features (N editions) lack both the decoder
//! and its libraries. Nothing here may link to those libraries, or the client
//! would not even start there.

use std::{
    ffi::c_void,
    mem::{ManuallyDrop, transmute},
    ptr, slice,
    sync::OnceLock,
};

use windows::{
    Win32::{
        Foundation::HMODULE,
        Media::MediaFoundation::{
            CMSAACDecMFT, IMFMediaBuffer, IMFMediaType, IMFSample, IMFTransform,
            MF_E_NO_MORE_TYPES, MF_E_TRANSFORM_NEED_MORE_INPUT, MF_E_TRANSFORM_STREAM_CHANGE,
            MF_MT_AAC_PAYLOAD_TYPE, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND,
            MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_MT_USER_DATA, MF_VERSION, MFAudioFormat_AAC,
            MFAudioFormat_Float, MFMediaType_Audio, MFSTARTUP_LITE, MFT_MESSAGE_COMMAND_DRAIN,
            MFT_MESSAGE_COMMAND_FLUSH, MFT_OUTPUT_DATA_BUFFER,
        },
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, CO_MTA_USAGE_COOKIE, CoCreateInstance, CoDecrementMTAUsage,
                CoIncrementMTAUsage,
            },
            LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
        },
    },
    core::{Error, HRESULT, Interface, PCSTR, Result, s, w},
};

use super::aac::Core;

/// Media Foundation time units per second.
const TICKS: u64 = 10_000_000;

pub(super) struct HeAac {
    transform: IMFTransform,
    output: IMFSample,
    buffer: IMFMediaBuffer,
    sample_rate: u32,
    channels: u32,
    drained: bool,
    /// Must be dropped after all of the fields above.
    session: Session,
}

impl HeAac {
    /// Fails if Windows has no decoder or the decoder rejects this stream.
    pub fn new(core: Core) -> Result<Self> {
        let session = Session::start()?;
        // SAFETY: plain COM calls with values that outlive them.
        let transform: IMFTransform =
            unsafe { CoCreateInstance(&CMSAACDecMFT, None, CLSCTX_INPROC_SERVER)? };
        let input = session.media_type()?;
        // SAFETY: as above.
        unsafe {
            input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            input.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
            input.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, core.sample_rate)?;
            input.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, core.channels)?;
            input.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?;
            input.SetBlob(&MF_MT_USER_DATA, &user_data(core))?;
            transform.SetInputType(0, &input, 0)?;
        }
        let (sample_rate, channels) = choose_output(&transform, None)?;
        // SAFETY: as above.
        let size = unsafe { transform.GetOutputStreamInfo(0)?.cbSize };
        let buffer = session.buffer(size)?;
        let output = session.sample(&buffer)?;
        Ok(Self {
            transform,
            output,
            buffer,
            sample_rate,
            channels,
            drained: false,
            session,
        })
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn channels(&self) -> u32 {
        self.channels
    }

    /// Discards the decoder state before a seek.
    pub fn reset(&mut self) -> Result<()> {
        self.drained = false;
        // SAFETY: a call on an interface that is alive.
        unsafe { self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0) }
    }

    /// Queues a packet whose first sample has the number `start`. Its audio is
    /// available after the next packet is queued. Must only be called after
    /// `take` returned `None`.
    pub fn put(&mut self, start: u64, packet: &[u8]) -> Result<()> {
        // The decoder holds on to the sample, so every packet needs its own.
        let buffer = self.session.buffer(packet.len() as u32)?;
        let sample = self.session.sample(&buffer)?;
        // SAFETY: the buffer has room for the packet and is locked while the
        // packet is written to it.
        unsafe {
            let mut data = ptr::null_mut();
            buffer.Lock(&mut data, None, None)?;
            ptr::copy_nonoverlapping(packet.as_ptr(), data, packet.len());
            buffer.Unlock()?;
            buffer.SetCurrentLength(packet.len() as u32)?;
            sample.SetSampleTime(scale(start, self.sample_rate.into(), TICKS) as i64)?;
            self.transform.ProcessInput(0, &sample, 0)
        }
    }

    /// Tells the decoder that no more packets follow the queued ones.
    pub fn drain(&mut self) -> Result<()> {
        self.drained = true;
        // SAFETY: a call on an interface that is alive.
        unsafe { self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0) }
    }

    pub fn is_drained(&self) -> bool {
        self.drained
    }

    /// Replaces `samples` with the interleaved samples of the next packet and
    /// returns the number of the first one. Returns `None` if the decoder needs
    /// more packets.
    pub fn take(&mut self, samples: &mut Vec<f32>) -> Result<Option<u64>> {
        loop {
            // SAFETY: nothing else uses the buffer during the call. The
            // reference in `output` is released below, whatever the result is.
            let result = unsafe {
                self.buffer.SetCurrentLength(0)?;
                let mut output = MFT_OUTPUT_DATA_BUFFER {
                    pSample: ManuallyDrop::new(Some(self.output.clone())),
                    ..Default::default()
                };
                let mut status = 0;
                let outputs = slice::from_mut(&mut output);
                let result = self.transform.ProcessOutput(0, outputs, &mut status);
                ManuallyDrop::drop(&mut output.pSample);
                ManuallyDrop::drop(&mut output.pEvents);
                result
            };
            match result {
                Ok(()) => break,
                Err(error) if error.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(None),
                Err(error) if error.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    choose_output(&self.transform, Some((self.sample_rate, self.channels)))?;
                }
                Err(error) => return Err(error),
            }
        }
        samples.clear();
        // SAFETY: the output type is float, and the decoder sets the number of
        // bytes it wrote. The buffer is locked while they are read.
        unsafe {
            let (mut data, mut len) = (ptr::null_mut(), 0);
            self.buffer.Lock(&mut data, None, Some(&mut len))?;
            let len = len as usize / size_of::<f32>();
            samples.extend_from_slice(slice::from_raw_parts(data.cast(), len));
            self.buffer.Unlock()?;
            let time = self.output.GetSampleTime()?.max(0) as u64;
            Ok(Some(scale(time, TICKS, self.sample_rate.into())))
        }
    }
}

/// Converts `count` from one unit to another. Both are given in units per second.
fn scale(count: u64, from: u64, to: u64) -> u64 {
    let (count, from, to) = (u128::from(count), u128::from(from), u128::from(to));
    ((count * to + from / 2) / from) as u64
}

/// Selects float output and returns its sample rate and channel count. With
/// `like`, only accepts an output type that has the same two values.
fn choose_output(transform: &IMFTransform, like: Option<(u32, u32)>) -> Result<(u32, u32)> {
    for index in 0.. {
        // SAFETY: calls on interfaces that are alive. The loop ends because
        // there is an error after the last type.
        unsafe {
            let output = transform.GetOutputAvailableType(0, index)?;
            if output.GetGUID(&MF_MT_SUBTYPE)? != MFAudioFormat_Float {
                continue;
            }
            let found = (
                output.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?,
                output.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?,
            );
            if like.is_none_or(|like| like == found) {
                transform.SetOutputType(0, &output, 0)?;
                return Ok(found);
            }
        }
    }
    Err(MF_E_NO_MORE_TYPES.into())
}

/// The fields that follow the `WAVEFORMATEX` in `HEAACWAVEINFO`, and then the
/// same configuration that MP4 files contain. It declares SBR, so the decoder
/// does not have to detect it. The decoder still detects parametric stereo.
fn user_data(core: Core) -> [u8; 12 + 10] {
    const SBR: u128 = 5;
    const LC: u128 = 2;
    const RATE_FOLLOWS: u128 = 15;

    let mut config = 0;
    let mut len = 0;
    for (value, bits) in [
        (SBR, 5),
        (RATE_FOLLOWS, 4),
        (core.sample_rate.into(), 24),
        (core.channels.into(), 4),
        (RATE_FOLLOWS, 4),
        (2 * u128::from(core.sample_rate), 24),
        (LC, 5),
        (0, 3),
    ] {
        config = config << bits | value;
        len += bits;
    }
    config <<= u128::BITS - len;

    let mut data = [0; 12 + 10];
    // The profile and level are not specified.
    data[2] = 0xfe;
    data[12..].copy_from_slice(&config.to_be_bytes()[..10]);
    data
}

/// Keeps Media Foundation and COM initialized.
struct Session {
    library: &'static Library,
    /// Lets threads use COM without initializing it themselves.
    com: CO_MTA_USAGE_COOKIE,
}

impl Session {
    fn start() -> Result<Self> {
        static LIBRARY: OnceLock<Result<Library>> = OnceLock::new();
        let library = LIBRARY.get_or_init(Library::load).as_ref();
        let library = library.map_err(Clone::clone)?;
        // SAFETY: the function has this signature. Every successful start is
        // followed by a shutdown.
        unsafe { (library.startup)(MF_VERSION, MFSTARTUP_LITE).ok()? };
        // SAFETY: a plain COM call, undone when this is dropped.
        match unsafe { CoIncrementMTAUsage() } {
            Ok(com) => Ok(Self { library, com }),
            Err(error) => {
                // SAFETY: as above.
                let _ = unsafe { (library.shutdown)() };
                Err(error)
            }
        }
    }

    fn media_type(&self) -> Result<IMFMediaType> {
        // SAFETY: the function has this signature and returns such an interface.
        unsafe { created(|out| (self.library.create_media_type)(out)) }
    }

    fn buffer(&self, size: u32) -> Result<IMFMediaBuffer> {
        // SAFETY: as above.
        unsafe { created(|out| (self.library.create_memory_buffer)(size, out)) }
    }

    fn sample(&self, buffer: &IMFMediaBuffer) -> Result<IMFSample> {
        // SAFETY: as above.
        unsafe {
            let sample: IMFSample = created(|out| (self.library.create_sample)(out))?;
            sample.AddBuffer(buffer)?;
            Ok(sample)
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: both were started, and nothing created with them is left.
        // Errors are ignored because nothing can be done about them.
        unsafe {
            let _ = CoDecrementMTAUsage(self.com);
            let _ = (self.library.shutdown)();
        }
    }
}

/// # Safety
///
/// If `create` succeeds, it must return a valid reference to a `T`.
unsafe fn created<T: Interface>(create: impl FnOnce(*mut *mut c_void) -> HRESULT) -> Result<T> {
    let mut made = ptr::null_mut();
    // SAFETY: guaranteed by the caller.
    unsafe {
        create(&mut made).ok()?;
        Ok(T::from_raw(made))
    }
}

type Function = unsafe extern "system" fn() -> isize;
type Startup = unsafe extern "system" fn(u32, u32) -> HRESULT;
type Shutdown = unsafe extern "system" fn() -> HRESULT;
type Create = unsafe extern "system" fn(*mut *mut c_void) -> HRESULT;
type CreateBuffer = unsafe extern "system" fn(u32, *mut *mut c_void) -> HRESULT;

/// Functions from `mfplat.dll`, which is never unloaded.
struct Library {
    startup: Startup,
    shutdown: Shutdown,
    create_media_type: Create,
    create_sample: Create,
    create_memory_buffer: CreateBuffer,
}

impl Library {
    fn load() -> Result<Self> {
        let name = w!("mfplat.dll");
        // SAFETY: a Windows library, loaded only from the system directory.
        let module = unsafe { LoadLibraryExW(name, None, LOAD_LIBRARY_SEARCH_SYSTEM32)? };
        // SAFETY: these are the documented signatures of the functions.
        unsafe {
            Ok(Self {
                startup: transmute::<Function, Startup>(function(module, s!("MFStartup"))?),
                shutdown: transmute::<Function, Shutdown>(function(module, s!("MFShutdown"))?),
                create_media_type: transmute::<Function, Create>(function(
                    module,
                    s!("MFCreateMediaType"),
                )?),
                create_sample: transmute::<Function, Create>(function(
                    module,
                    s!("MFCreateSample"),
                )?),
                create_memory_buffer: transmute::<Function, CreateBuffer>(function(
                    module,
                    s!("MFCreateMemoryBuffer"),
                )?),
            })
        }
    }
}

fn function(module: HMODULE, name: PCSTR) -> Result<Function> {
    // SAFETY: the module stays loaded, and the name is a literal.
    unsafe { GetProcAddress(module, name) }.ok_or_else(Error::from_thread)
}
