//! Decodes a file to stereo samples at the file's own sample rate. The output
//! is exactly the recording, without encoder delay and padding.

mod aac;
mod he_aac;
mod mp3;
mod mp4;

use std::{
    collections::VecDeque,
    io::{self, Read, Seek, SeekFrom},
    mem,
    time::Duration,
};

use symphonia::{
    core::{
        audio::{Channels, GenericAudioBufferRef, Position},
        codecs::{
            CodecParameters,
            audio::{
                AudioCodecId, AudioCodecParameters, AudioDecoder, AudioDecoderOptions,
                well_known::{
                    CODEC_ID_AAC, CODEC_ID_ALAC, CODEC_ID_FLAC, CODEC_ID_MP3, CODEC_ID_OPUS,
                    CODEC_ID_VORBIS,
                },
            },
        },
        errors::{Error as Symphonia, SeekErrorKind},
        formats::{FormatReader, SeekMode, SeekTo, TrackType},
        io::{MediaSourceStream, ReadBytes},
        packet::{Packet, PacketBuilder},
        units::{Duration as Ticks, Timestamp},
    },
    default::{
        formats::{AdtsReader, FlacReader, IsoMp4Reader, OggReader, WavReader},
        get_codecs,
    },
};

use self::{aac::Core, he_aac::HeAac, mp3::Mp3};
use crate::{Error, Part, Result, Unsupported, source::SourceReader};

/// Consecutive damaged packets after which decoding fails: about a second.
const MAX_DAMAGED: u32 = 50;
/// Longest gap in the middle of a file that is filled with silence, in seconds.
const MAX_GAP: u64 = 10;
/// No codec has more samples per packet.
const MAX_PACKET: u64 = 1 << 16;
/// In samples. Far longer than any real recording.
const MAX_LENGTH: u64 = 1 << 40;
/// Far louder than any valid sample, where 1 is full scale.
const MAX_SAMPLE: f32 = 1e6;
/// MP3 frames to decode before the requested one. The output of a frame depends
/// on the previous frame, and its data may start several frames earlier.
const MP3_LEAD: u64 = 10;
/// The same for AAC, in samples.
const AAC_LEAD: u64 = 2048;
/// HE-AAC needs longer until the upper half of the spectrum is correct. SBR
/// data is coded as differences, and its headers are only sent now and then.
const HE_AAC_LEAD: Duration = Duration::from_secs(1);
/// The same for Vorbis: half of its longest block, of which only the end is
/// decoded correctly.
const VORBIS_LEAD: u64 = 4096;

/// The detected format of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Format {
    pub codec: Codec,
    pub sample_rate: u32,
    pub channels: u16,
    /// Bits per sample, for lossless codecs.
    pub bits: Option<u32>,
    /// `None` if the file does not specify it. For MP3 files that do not
    /// specify it and for AAC without a container, this is an estimate.
    pub duration: Option<Duration>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    Mp3,
    Aac,
    Flac,
    Alac,
    Vorbis,
    Pcm,
}

enum Backend {
    Symphonia(Box<dyn AudioDecoder>),
    HeAac {
        decoder: HeAac,
        /// Decodes the AAC-LC core to detect damaged packets.
        check: Box<dyn AudioDecoder>,
        core: Core,
    },
}

enum Demuxer {
    Mp3(Mp3<SourceReader>),
    Container(Container),
}

struct Container {
    reader: Box<dyn FormatReader>,
    kind: Kind,
    track: u32,
    /// Units per second of the container's timestamps.
    timescale: u64,
    /// The timestamp of the first decoded sample. In Ogg, timestamp zero is the
    /// first sample of the recording.
    origin: i64,
    /// Samples to decode before the target of a seek.
    lead: u64,
    /// The next packet is the first one, or the first one after a seek.
    cold: bool,
    /// Packets that were read ahead to detect SBR.
    ahead: VecDeque<Packet>,
    /// For decoders with delayed output: the number of the sample after the
    /// last packet that was passed to the decoder.
    fed: u64,
}

pub(crate) struct Decoder {
    demuxer: Demuxer,
    backend: Backend,
    format: Format,
    mix: Vec<[f32; 2]>,
    /// The recording is `length` samples long and starts after the first `skip`
    /// decoded samples.
    skip: u64,
    length: Option<u64>,
    /// Numbers of the next sample to decode and the next sample to return. Both
    /// count from the first decoded sample.
    decoded: u64,
    wanted: u64,
    /// A read or seek failed, so the file position does not match `decoded`.
    astray: bool,
    damaged: u32,
    samples: Vec<f32>,
}

impl Decoder {
    pub fn open(source: SourceReader) -> Result<Self> {
        let (kind, start) = identify(source.clone())?;
        let options = AudioDecoderOptions::default().gapless(false);

        if kind == Kind::Mp3 {
            let size = source.size();
            let demuxer = Mp3::open(source, start, size)?;
            let header = demuxer.header();
            let mut params = AudioCodecParameters::new();
            params
                .for_codec(CODEC_ID_MP3)
                .with_sample_rate(header.sample_rate);
            return Ok(Self {
                backend: Backend::Symphonia(get_codecs().make_audio_decoder(&params, &options)?),
                format: Format {
                    codec: Codec::Mp3,
                    sample_rate: header.sample_rate,
                    channels: header.channels,
                    bits: None,
                    duration: Some(duration(demuxer.estimate, header.sample_rate)),
                },
                mix: Vec::new(),
                skip: demuxer.skip,
                length: demuxer.length,
                decoded: 0,
                wanted: demuxer.skip,
                astray: false,
                damaged: 0,
                samples: Vec::new(),
                demuxer: Demuxer::Mp3(demuxer),
            });
        }

        let mp4 = match kind {
            Kind::Mp4 => Some(mp4::read(source.clone())?),
            _ => None,
        };
        if let Some(mp4) = &mp4 {
            check_mp4_codec(mp4.codec)?;
        }
        let mut stream = MediaSourceStream::new(Box::new(source), Default::default());
        stream.seek(SeekFrom::Start(start))?;
        let reader: Box<dyn FormatReader> = match kind {
            Kind::Flac => Box::new(FlacReader::try_new(stream, Default::default())?),
            Kind::Wav => Box::new(WavReader::try_new(stream, Default::default())?),
            Kind::Ogg => Box::new(OggReader::try_new(stream, Default::default())?),
            Kind::Adts => Box::new(AdtsReader::try_new(stream, Default::default())?),
            _ => {
                // The reader expects the first four bytes to have been read.
                stream.read_quad_bytes()?;
                Box::new(IsoMp4Reader::try_new(stream, Default::default())?)
            }
        };

        let no_track = match kind {
            // The reader omits streams with an unknown codec.
            Kind::Ogg => other("an unknown codec in Ogg"),
            _ => Error::Damaged("no audio track".into()),
        };
        let track = reader.default_track(TrackType::Audio);
        let track = track.ok_or(no_track)?.clone();
        if kind == Kind::Ogg && reader.tracks().len() > 1 {
            // A seek would never finish.
            return Err(other("Ogg with several streams"));
        }
        let Some(CodecParameters::Audio(params)) = &track.codec_params else {
            return Err(Error::Damaged("no audio track".into()));
        };
        let codec_kind = codec_kind(params.codec);
        let mut container = Container {
            kind,
            track: track.id,
            timescale: track
                .time_base
                .map_or(params.sample_rate.map_or(0, u64::from), |base| {
                    u64::from(base.denom.get()) / u64::from(base.numer.get())
                })
                .max(1),
            // In all other containers it is zero.
            origin: match kind {
                Kind::Ogg => track.start_ts.get(),
                _ => 0,
            },
            lead: match codec_kind {
                Codec::Aac => AAC_LEAD,
                Codec::Vorbis => VORBIS_LEAD,
                _ => 0,
            },
            cold: true,
            ahead: VecDeque::new(),
            fed: 0,
            reader,
        };
        let core = match codec_kind {
            Codec::Aac => container.he_aac(params)?,
            _ => None,
        };
        let (backend, sample_rate, channels, bits) = match core {
            Some(core) => {
                let decoder = HeAac::new(core).map_err(|error| {
                    log::warn!("Windows cannot decode HE-AAC: {error}");
                    other("HE-AAC on this Windows installation")
                })?;
                let (rate, channels) = (decoder.sample_rate(), decoder.channels());
                let check = plain_decoder(core)?;
                let backend = Backend::HeAac {
                    decoder,
                    check,
                    core,
                };
                (backend, Some(rate), channels as usize, None)
            }
            None => {
                let codec = get_codecs()
                    .make_audio_decoder(params, &options)
                    .map_err(|error| explain(error, params))?;
                // The decoder can be more accurate than the container.
                let params = codec.codec_params();
                let channels = params.channels.as_ref().map_or(0, Channels::count);
                let (rate, bits) = (params.sample_rate, params.bits_per_sample);
                (Backend::Symphonia(codec), rate, channels, bits)
            }
        };
        let sample_rate = sample_rate
            // Wider than any real file needs, and supported by the resampler.
            .filter(|rate| (4_000..=768_000).contains(rate))
            .ok_or(Error::Damaged("no usable sample rate".into()))?;
        let to_samples = |ticks: u64, timescale: u32| {
            (u128::from(ticks) * u128::from(sample_rate) / u128::from(timescale)) as u64
        };
        let (skip, length) = match (&mp4, kind) {
            (Some(mp4), _) => {
                let mut skip = to_samples(mp4.skip, mp4.timescale);
                let length = mp4.length.map(|length| to_samples(length, mp4.timescale));
                if let Some(core) = core
                    && mp4.skips_encoder_only
                {
                    let late = to_samples(aac::SBR_DELAY, core.sample_rate);
                    let end = skip + late + length.unwrap_or(0);
                    let decoded = mp4.decoded.map(|all| to_samples(all, mp4.timescale));
                    if decoded.is_none_or(|decoded| end <= decoded) {
                        skip += late;
                    }
                }
                (skip, length)
            }
            (None, Kind::Ogg) => {
                // `num_frames` is the timestamp of the end, not a length.
                let origin = container.origin;
                if origin.unsigned_abs() > MAX_LENGTH {
                    return Err(Error::Damaged("no usable timestamps".into()));
                }
                let start = (origin + i64::from(track.delay.unwrap_or(0))).max(0);
                let end = track.num_frames.filter(|end| *end < MAX_LENGTH);
                let length = end.map(|end| end.saturating_sub(start as u64));
                ((start - origin) as u64, length)
            }
            // `num_frames` is only an estimate based on the first packets.
            (None, Kind::Adts) => (0, None),
            (None, _) => (0, track.num_frames),
        };
        let mut frames = track.num_frames;
        if core.is_some() {
            container.lead = sample_at(HE_AAC_LEAD, sample_rate);
            // The container may count samples at the rate of the AAC-LC core.
            frames = frames.map(|frames| container.samples(frames, sample_rate));
        }
        let estimate = length.or(frames);
        Ok(Self {
            format: Format {
                codec: codec_kind,
                sample_rate,
                channels: channels as u16,
                bits: match codec_kind {
                    Codec::Flac | Codec::Alac | Codec::Pcm => bits,
                    Codec::Mp3 | Codec::Aac | Codec::Vorbis => None,
                },
                duration: estimate.map(|length| duration(length, sample_rate)),
            },
            mix: match (&backend, channels) {
                (Backend::Symphonia(_), _) => Vec::new(),
                (Backend::HeAac { .. }, 1) => vec![[1.0; 2]],
                (Backend::HeAac { .. }, _) => vec![[1.0, 0.0], [0.0, 1.0]],
            },
            skip,
            length,
            decoded: 0,
            wanted: skip,
            astray: false,
            damaged: 0,
            samples: Vec::new(),
            demuxer: Demuxer::Container(container),
            backend,
        })
    }

    /// Restricts the decoder to a part of the recording. All positions are then
    /// relative to the start of that part.
    pub fn cut(&mut self, part: Part) -> Result<()> {
        let rate = self.format.sample_rate;
        let end = part.end.map(|end| sample_at(end, rate));
        let end = self.length.into_iter().chain(end).min();
        let start = sample_at(part.start, rate).min(end.unwrap_or(u64::MAX));
        self.skip += start;
        self.length = end.map(|end| end - start);
        self.format.duration = match self.length {
            Some(length) => Some(duration(length, rate)),
            None => self
                .format
                .duration
                .map(|all| all.saturating_sub(part.start)),
        };
        if start > 0 { self.seek(0) } else { Ok(()) }
    }

    pub fn format(&self) -> &Format {
        &self.format
    }

    /// Number of the next sample that `read` returns.
    pub fn position(&self) -> u64 {
        self.wanted - self.skip
    }

    /// Length of the recording in samples, as far as it is known.
    pub fn expected(&self) -> Option<u64> {
        self.length.or_else(|| match &self.demuxer {
            Demuxer::Mp3(mp3) => Some((mp3.skip + mp3.expected()?).saturating_sub(self.skip)),
            Demuxer::Container(_) => None,
        })
    }

    /// Makes `read` continue from exactly this sample.
    pub fn seek(&mut self, sample: u64) -> Result<()> {
        let wanted = self.skip + sample.min(self.length.unwrap_or(u64::MAX - self.skip));
        if wanted == self.wanted && !self.astray {
            return Ok(());
        }
        self.astray = true;
        self.wanted = wanted;
        self.damaged = 0;
        match &mut self.backend {
            Backend::Symphonia(codec) => codec.reset(),
            Backend::HeAac { decoder, check, .. } => {
                decoder.reset().map_err(crashed)?;
                check.reset();
            }
        }
        self.decoded = match &mut self.demuxer {
            Demuxer::Mp3(mp3) => {
                let per_frame = mp3.header().samples();
                let frame = (self.wanted / per_frame).saturating_sub(MP3_LEAD);
                mp3.seek(frame)?;
                frame * per_frame
            }
            Demuxer::Container(container) => {
                container.seek(self.wanted, self.format.sample_rate)?
            }
        };
        self.astray = false;
        Ok(())
    }

    /// Appends the next few samples, interleaved. Returns false at the end.
    pub fn read(&mut self, out: &mut Vec<f32>) -> Result<bool> {
        loop {
            let end = self.length.map_or(u64::MAX, |length| self.skip + length);
            if self.wanted >= end {
                return Ok(false);
            }
            let decoded = self.decode();
            self.astray |= decoded.is_err();
            let Some(count) = decoded? else {
                return Ok(false);
            };
            let start = self.decoded;
            self.decoded += count as u64;
            if start > self.wanted {
                // Samples are missing, or the container could not seek to an
                // earlier position.
                let gap = start.min(end) - self.wanted;
                out.resize(out.len() + 2 * gap as usize, 0.0);
                self.wanted += gap;
            }
            let from = self.wanted.saturating_sub(start).min(count as u64) as usize;
            let to = end.saturating_sub(start).min(count as u64) as usize;
            if from < to {
                self.mix_down(from, to, count, out);
                self.wanted = start + to as u64;
                return Ok(true);
            }
        }
    }

    /// Decodes a packet into `samples` and returns the samples per channel.
    fn decode(&mut self) -> Result<Option<usize>> {
        let codec = match &mut self.backend {
            Backend::Symphonia(codec) => codec,
            Backend::HeAac { .. } => return self.decode_he_aac(),
        };
        let mut leads_in = false;
        let (decoded, count) = match &mut self.demuxer {
            Demuxer::Mp3(mp3) => {
                let count = mp3.header().samples();
                let Some(frame) = mp3.next_frame()? else {
                    return Ok(None);
                };
                let packet = PacketBuilder::new()
                    .track_id(0)
                    .pts(Timestamp::ZERO)
                    .dur(Ticks::new(count))
                    .data_by_ref(frame)
                    .build_packet_ref();
                (codec.decode_ref(&packet), count)
            }
            Demuxer::Container(container) => {
                let Some(packet) = container.next()? else {
                    return Ok(None);
                };
                let rate = self.format.sample_rate;
                if let Some(start) = container.start(&packet, self.decoded, rate) {
                    self.decoded = start;
                }
                let count = container.count(&packet, rate);
                leads_in = mem::take(&mut container.cold) && self.format.codec == Codec::Vorbis;
                (codec.decode(&packet), count)
            }
        };
        match decoded {
            Ok(buffer) => {
                self.damaged = 0;
                buffer.copy_to_vec_interleaved(&mut self.samples);
                silence_damage(&mut self.samples);
                if self.mix.len() != buffer.num_planes() {
                    self.mix = stereo_mix(&buffer);
                }
                if leads_in {
                    // The first Vorbis block only prepares the next one. Its
                    // output is even shorter than the duration of the packet.
                    self.samples.clear();
                    return Ok(Some(count as usize));
                }
                Ok(Some(buffer.frames()))
            }
            // After the first packet, an unsupported feature also means that
            // the packet is damaged. Silence in its place keeps the timing
            // correct.
            Err(error)
                if self.damaged < MAX_DAMAGED
                    && (!self.mix.is_empty() || !matches!(error, Symphonia::Unsupported(_))) =>
            {
                self.damaged += 1;
                self.samples.clear();
                Ok(Some(count as usize))
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Same as `decode`, for HE-AAC. The decoder returns the audio of a packet
    /// with a delay, and none at all for a damaged packet.
    fn decode_he_aac(&mut self) -> Result<Option<usize>> {
        let (
            Backend::HeAac {
                decoder,
                check,
                core,
            },
            Demuxer::Container(container),
        ) = (&mut self.backend, &mut self.demuxer)
        else {
            unreachable!("HE-AAC is only detected in containers");
        };
        let rate = self.format.sample_rate;
        let end = self.length.map_or(u64::MAX, |length| self.skip + length);
        loop {
            if let Some(start) = decoder.take(&mut self.samples).map_err(crashed)? {
                // If `start` is later, the previous packets had no output.
                self.decoded = self.decoded.max(start);
                silence_damage(&mut self.samples);
                return Ok(Some(self.samples.len() / self.mix.len()));
            }
            if decoder.is_drained() {
                // The last packets may have been damaged.
                let missing = container.fed.saturating_sub(self.decoded);
                self.samples.clear();
                return Ok((missing > 0).then_some(missing as usize));
            }
            // Stop before the end of the file, because the MP4 reader cannot
            // seek back once it has reached it.
            let packet = match container.fed < end {
                true => container.next()?,
                false => None,
            };
            let Some(packet) = packet else {
                decoder.drain().map_err(crashed)?;
                continue;
            };
            // For damaged packets, Windows makes up audio without an error.
            match check.decode(&packet) {
                Ok(_) => self.damaged = 0,
                Err(_) if self.damaged < MAX_DAMAGED => {
                    self.damaged += 1;
                    // The decoder takes its channels from the first packet and
                    // never changes them. That may have been this packet.
                    *check = plain_decoder(*core)?;
                }
                Err(_) => return Err(Error::Damaged("too many damaged packets in a row".into())),
            }
            let next = container.fed.max(self.decoded);
            let start = container.start(&packet, next, rate).unwrap_or(next);
            container.fed = start + container.count(&packet, rate);
            if !packet.data.is_empty() {
                decoder.put(start, &packet.data).map_err(crashed)?;
            }
        }
    }

    fn mix_down(&self, from: usize, to: usize, count: usize, out: &mut Vec<f32>) {
        let channels = self.mix.len();
        if self.samples.is_empty() {
            out.resize(out.len() + 2 * (to - from), 0.0);
            return;
        }
        debug_assert_eq!(self.samples.len(), count * channels);
        let samples = &self.samples[from * channels..to * channels];
        match channels {
            2 => out.extend_from_slice(samples),
            1 => out.extend(samples.iter().flat_map(|&sample| [sample; 2])),
            _ => out.extend(samples.chunks_exact(channels).flat_map(|frame| {
                frame
                    .iter()
                    .zip(&self.mix)
                    .fold([0.0; 2], |[left, right], (sample, gain)| {
                        [left + sample * gain[0], right + sample * gain[1]]
                    })
            })),
        }
    }
}

impl Container {
    fn next(&mut self) -> Result<Option<Packet>> {
        match self.ahead.pop_front() {
            Some(packet) => Ok(Some(packet)),
            None => self.read(),
        }
    }

    /// Returns the number of the first sample of a packet. This is not always
    /// `next`, because the reader can skip damaged data without an error.
    /// Returns `None` if the timestamp is unusable, for example if it is
    /// damaged as well.
    fn start(&self, packet: &Packet, next: u64, sample_rate: u32) -> Option<u64> {
        let rate = u64::from(sample_rate);
        let start = packet.pts.get().saturating_sub(self.origin).max(0) as u64;
        let is_exact = rate.is_multiple_of(self.timescale);
        let start = is_exact.then(|| start.saturating_mul(rate / self.timescale))?;
        (start < next + MAX_GAP * rate).then_some(start.max(next))
    }

    /// Returns the duration of a packet in samples.
    fn count(&self, packet: &Packet, sample_rate: u32) -> u64 {
        let ticks = packet.dur.get() + packet.trim_start.get() + packet.trim_end.get();
        self.samples(ticks, sample_rate).min(MAX_PACKET)
    }

    fn samples(&self, ticks: u64, sample_rate: u32) -> u64 {
        (u128::from(ticks) * u128::from(sample_rate) / u128::from(self.timescale)) as u64
    }

    fn read(&mut self) -> Result<Option<Packet>> {
        loop {
            match self.reader.next_packet() {
                Ok(Some(packet)) if packet.track_id == self.track => return Ok(Some(packet)),
                Ok(Some(_)) => {}
                Ok(None) => return Ok(None),
                Err(error) if is_end(&error) => return Ok(None),
                // Another recording starts here.
                Err(Symphonia::ResetRequired) => return Ok(None),
                // This was not a frame after all. The reader continues after it.
                Err(Symphonia::DecodeError(_)) if self.kind == Kind::Adts => {}
                Err(error) => return Err(error.into()),
            }
        }
    }

    /// Returns the parameters of the AAC-LC core if this is HE-AAC.
    fn he_aac(&mut self, params: &AudioCodecParameters) -> Result<Option<Core>> {
        let (core, sbr) = match params.extra_data.as_deref().map(aac::Config::read) {
            Some(Some(config)) => (config.core, config.sbr),
            // symphonia reports what is wrong with it.
            Some(None) => return Ok(None),
            None => {
                let core = Core {
                    sample_rate: params.sample_rate.unwrap_or(0),
                    channels: params.channels.as_ref().map_or(0, Channels::count) as u32,
                };
                (core, None)
            }
        };
        if !sbr.unwrap_or_else(|| self.has_sbr()) {
            return Ok(None);
        }
        if !(1..=2).contains(&core.channels) {
            return Err(other(AAC_WITH_LIMITS));
        }
        Ok(Some(core))
    }

    /// Reads ahead and checks the packets for SBR. Identical packets count as
    /// one, because in silence a false match would repeat in all of them.
    fn has_sbr(&mut self) -> bool {
        let mut sample: Vec<usize> = Vec::new();
        // An error is ignored here because the next read returns it again.
        while sample.len() < aac::SAMPLED
            && self.ahead.len() < aac::FARTHEST
            && let Ok(Some(packet)) = self.read()
        {
            let is_same = |at: &usize| self.ahead[*at].data == packet.data;
            if !sample.iter().any(is_same) {
                sample.push(self.ahead.len());
            }
            self.ahead.push_back(packet);
        }
        aac::found(sample.iter().map(|at| &self.ahead[*at]))
    }

    /// Seeks to a packet at or before `sample` and returns the number of its
    /// first sample.
    fn seek(&mut self, sample: u64, sample_rate: u32) -> Result<u64> {
        let rate = u128::from(sample_rate);
        let timescale = u128::from(self.timescale);
        let second = u64::from(sample_rate);
        self.ahead.clear();
        self.cold = true;
        self.fed = 0;
        // The FLAC and Ogg readers seek by bisection, which fails close to the
        // end of the file and can land too late. Starting further back works.
        let mut result = Err(Error::Damaged("cannot seek".into()));
        let least = if self.kind == Kind::Ogg { self.lead } else { 0 };
        for back in [self.lead, second, 10 * second, u64::MAX] {
            let from = u128::from(sample.saturating_sub(back));
            let ts = Timestamp::new((from * timescale / rate) as i64 + self.origin);
            let track_id = self.track;
            let seeked = loop {
                let to = SeekTo::Timestamp { ts, track_id };
                match self.reader.seek(SeekMode::Accurate, to) {
                    // As in `read`.
                    Err(Symphonia::DecodeError(_)) if self.kind == Kind::Adts => {}
                    seeked => break seeked,
                }
            };
            match seeked {
                Ok(seeked) => {
                    let at = seeked.actual_ts.get().saturating_sub(self.origin).max(0) as u128;
                    let at = (at * rate / timescale) as u64;
                    result = Ok(at);
                    if at + least <= sample || at == 0 {
                        break;
                    }
                }
                Err(error)
                    if is_end(&error)
                        || matches!(error, Symphonia::SeekError(SeekErrorKind::OutOfRange)) => {}
                Err(error) => return Err(error.into()),
            }
        }
        result.and_then(|at| {
            if at > sample + MAX_GAP * second {
                return Err(Error::Damaged("cannot seek".into()));
            }
            Ok(at)
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Mp3,
    Mp4,
    Flac,
    Wav,
    Ogg,
    /// AAC without a container.
    Adts,
}

/// Detects the format from its first bytes. Also returns their position,
/// because tags may come before them.
fn identify(mut file: SourceReader) -> Result<(Kind, u64)> {
    let mut start = 0;
    loop {
        file.seek(SeekFrom::Start(start))?;
        let mut head = [0; 12];
        match file.read_exact(&mut head) {
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
                return Err(Error::Unrecognized);
            }
            result => result?,
        }
        let kind = match &head {
            [b'I', b'D', b'3', _, _, flags, a, b, c, d, ..] => {
                let size = [a, b, c, d]
                    .iter()
                    .fold(0, |size, &&byte| size << 7 | u64::from(byte & 0x7f));
                let footer = if flags & 0x10 != 0 { 10 } else { 0 };
                start += 10 + size + footer;
                continue;
            }
            [b'f', b'L', b'a', b'C', ..] => Kind::Flac,
            [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'A', b'V', b'E'] => Kind::Wav,
            [_, _, _, _, b'f', b't', b'y', b'p', ..] => Kind::Mp4,
            // AC-3 and E-AC-3 without a container.
            [0x0b, 0x77, ..] => return Err(Error::Unsupported(Unsupported::Dolby)),
            [b'O', b'g', b'g', b'S', ..] => Kind::Ogg,
            [b'M', b'A', b'C', b' ', ..] => return Err(other("Monkey's Audio")),
            &[0xff, sync, profile, a, b, c, ..] if sync & 0xf6 == 0xf0 => {
                let length = u64::from(a & 3) << 11 | u64::from(b) << 3 | u64::from(c) >> 5;
                file.seek(SeekFrom::Start(start + length))?;
                let mut next = [0; 2];
                match file.read_exact(&mut next) {
                    Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {}
                    result => result?,
                }
                match next {
                    // A single frame, or a tag after the last one.
                    [0, 0] | [b'T', b'A'] => {}
                    [0xff, sync] if sync & 0xf6 == 0xf0 => {}
                    _ => return Ok((Kind::Mp3, start)),
                }
                if profile >> 6 != 1 {
                    return Err(other(AAC_WITH_LIMITS));
                }
                Kind::Adts
            }
            // MP3 files have no signature. `Mp3::open` searches for frames.
            _ => Kind::Mp3,
        };
        return Ok((kind, start));
    }
}

fn check_mp4_codec(codec: [u8; 4]) -> Result<()> {
    match &codec {
        b"mp4a" | b"fLaC" | b"alac" => Ok(()),
        b"ec-3" | b"ac-3" | b"ac-4" => Err(Error::Unsupported(Unsupported::Dolby)),
        b"av3a" => Err(Error::Unsupported(Unsupported::AudioVivid)),
        _ => Err(Error::Unsupported(Unsupported::Other(
            format!("the codec \"{}\"", codec.escape_ascii()).into(),
        ))),
    }
}

const AAC_WITH_LIMITS: &str = "AAC other than LC and HE with up to two channels";

/// Names the unsupported codec, which symphonia's error does not.
fn explain(error: Symphonia, params: &AudioCodecParameters) -> Error {
    match error {
        Symphonia::Unsupported(_) if params.codec == CODEC_ID_AAC => other(AAC_WITH_LIMITS),
        Symphonia::Unsupported(_) if params.codec == CODEC_ID_OPUS => other("Opus"),
        error => error.into(),
    }
}

fn other(what: &'static str) -> Error {
    Error::Unsupported(Unsupported::Other(what.into()))
}

fn codec_kind(codec: AudioCodecId) -> Codec {
    match codec {
        CODEC_ID_MP3 => Codec::Mp3,
        CODEC_ID_AAC => Codec::Aac,
        CODEC_ID_FLAC => Codec::Flac,
        CODEC_ID_ALAC => Codec::Alac,
        CODEC_ID_VORBIS => Codec::Vorbis,
        // PCM is the only other built-in decoder.
        _ => Codec::Pcm,
    }
}

/// Creates a decoder for the AAC-LC core of HE-AAC.
fn plain_decoder(core: Core) -> Result<Box<dyn AudioDecoder>> {
    let mut params = AudioCodecParameters::new();
    params
        .for_codec(CODEC_ID_AAC)
        .with_sample_rate(core.sample_rate)
        .with_channels(match core.channels {
            1 => Position::FRONT_LEFT.into(),
            _ => (Position::FRONT_LEFT | Position::FRONT_RIGHT).into(),
        });
    let options = AudioDecoderOptions::default().gapless(false);
    Ok(get_codecs().make_audio_decoder(&params, &options)?)
}

/// Even a damaged file should not cause such an error.
fn crashed(error: windows::core::Error) -> Error {
    Error::Damaged(format!("the Windows decoder failed: {error}").into())
}

/// Silences samples that are NaN, infinite or far too loud. The filters and the
/// resampler would spread them to everything that follows.
fn silence_damage(samples: &mut [f32]) {
    for sample in samples {
        if !(-MAX_SAMPLE..=MAX_SAMPLE).contains(sample) {
            *sample = 0.0;
        }
    }
}

/// Whether the file ended early. The audio before that is still played.
fn is_end(error: &Symphonia) -> bool {
    matches!(error, Symphonia::IoError(error) if error.kind() == io::ErrorKind::UnexpectedEof)
}

pub(crate) fn duration(samples: u64, rate: u32) -> Duration {
    let nanos = u128::from(samples) * 1_000_000_000 / u128::from(rate);
    Duration::from_nanos(nanos as u64)
}

/// Returns the sample closest to `time`.
pub(crate) fn sample_at(time: Duration, rate: u32) -> u64 {
    ((time.as_nanos() * u128::from(rate) + 500_000_000) / 1_000_000_000) as u64
}

/// Gains of each channel in the left and right output (ITU-R BS.775, without
/// the LFE channel).
fn stereo_mix(buffer: &GenericAudioBufferRef<'_>) -> Vec<[f32; 2]> {
    const LEFT: Position = Position::FRONT_LEFT;
    const RIGHT: Position = Position::FRONT_RIGHT;
    const HALF: f32 = std::f32::consts::FRAC_1_SQRT_2;

    let channels = buffer.spec().channels();
    let Channels::Positioned(positions) = channels else {
        // Without channel positions, the first two are left and right.
        return (0..channels.count())
            .map(|channel| match channel {
                0 => [1.0, 0.0],
                1 => [0.0, 1.0],
                _ => [0.0; 2],
            })
            .collect();
    };
    let to_left = Position::REAR_LEFT | Position::SIDE_LEFT | Position::FRONT_LEFT_CENTER;
    let to_right = Position::REAR_RIGHT | Position::SIDE_RIGHT | Position::FRONT_RIGHT_CENTER;
    let to_both = Position::FRONT_CENTER | Position::REAR_CENTER;
    positions
        .iter()
        .map(|position| match position {
            LEFT => [1.0, 0.0],
            RIGHT => [0.0, 1.0],
            _ if to_left.contains(position) => [HALF, 0.0],
            _ if to_right.contains(position) => [0.0, HALF],
            _ if to_both.contains(position) => [HALF; 2],
            _ => [0.0; 2],
        })
        .collect()
}

#[cfg(test)]
mod tests;
