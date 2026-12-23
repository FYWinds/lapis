//! From the bytes of a file to stereo samples at the file's own rate, exactly
//! the ones the recording consists of.

mod aac;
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

use self::mp3::Mp3;
use crate::{Error, Part, Result, Unsupported, source::SourceReader};

/// Damaged packets in a row after which the file is given up: about a second.
const MAX_DAMAGED: u32 = 50;
/// Seconds that can be missing in the middle and are played as silence.
const MAX_GAP: u64 = 10;
/// No codec has more samples in a packet.
const MAX_PACKET: u64 = 1 << 16;
/// Decades of sound.
const MAX_LENGTH: u64 = 1 << 40;
/// Far louder than anything a file can mean by 1 being full scale.
const MAX_SAMPLE: f32 = 1e6;
/// MP3 frames to decode before the wanted one. The sound of a frame depends on
/// the one before it, and its data may start several frames earlier.
const MP3_LEAD: u64 = 10;
/// The same for AAC, in samples.
const AAC_LEAD: u64 = 2048;
/// And for Vorbis: half of its longest block, of which only the end comes out
/// right.
const VORBIS_LEAD: u64 = 4096;

/// What a file turned out to be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Format {
    pub codec: Codec,
    pub sample_rate: u32,
    pub channels: u16,
    /// Per sample, for codecs that keep them all.
    pub bits: Option<u32>,
    /// Missing when the file does not say. An estimate for MP3 files that do
    /// not say, and for AAC without a container.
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
    /// The timestamp of the first sample that is decoded. Ogg gives zero to the
    /// first one of the recording.
    origin: i64,
    /// Samples to decode before a wanted one.
    lead: u64,
    /// The next packet comes after a jump, or is the first one.
    cold: bool,
    /// Packets that were looked at before their turn.
    ahead: VecDeque<Packet>,
}

pub(crate) struct Decoder {
    demuxer: Demuxer,
    codec: Box<dyn AudioDecoder>,
    format: Format,
    mix: Vec<[f32; 2]>,
    /// The recording is `length` samples after the first `skip` decoded ones.
    skip: u64,
    length: Option<u64>,
    /// Number of the next sample to be decoded, and of the next to be given
    /// out. Both count from the first decoded one.
    decoded: u64,
    wanted: u64,
    /// Reading or seeking broke off, so the file is not where `decoded` says.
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
                codec: get_codecs().make_audio_decoder(&params, &options)?,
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
                // It expects to be past the four bytes that gave it away.
                stream.read_quad_bytes()?;
                Box::new(IsoMp4Reader::try_new(stream, Default::default())?)
            }
        };

        let no_track = match kind {
            // Those with a codec it does not know are not there.
            Kind::Ogg => other("an unknown codec in Ogg"),
            _ => Error::Damaged("no sound track".into()),
        };
        let track = reader.default_track(TrackType::Audio).ok_or(no_track)?;
        if kind == Kind::Ogg && reader.tracks().len() > 1 {
            // A jump would never come to an end.
            return Err(other("Ogg with several streams"));
        }
        let Some(CodecParameters::Audio(params)) = &track.codec_params else {
            return Err(Error::Damaged("no sound track".into()));
        };
        let codec = get_codecs()
            .make_audio_decoder(params, &options)
            .map_err(|error| explain(error, params))?;
        // The decoder may know better than the container.
        let params = codec.codec_params();
        let sample_rate = params
            .sample_rate
            // Beyond any real file, and within what can be converted.
            .filter(|rate| (4_000..=768_000).contains(rate))
            .ok_or(Error::Damaged("no usable sample rate".into()))?;
        let to_samples = |ticks: u64, timescale: u32| {
            (u128::from(ticks) * u128::from(sample_rate) / u128::from(timescale)) as u64
        };
        let mut origin = 0;
        let (skip, length) = match (&mp4, kind) {
            (Some(mp4), _) => (
                to_samples(mp4.skip, mp4.timescale),
                mp4.length.map(|length| to_samples(length, mp4.timescale)),
            ),
            (None, Kind::Ogg) => {
                // The end is a timestamp, not a length.
                origin = track.start_ts.get();
                if origin.unsigned_abs() > MAX_LENGTH {
                    return Err(Error::Damaged("no usable timestamps".into()));
                }
                let start = (origin + i64::from(track.delay.unwrap_or(0))).max(0);
                let end = track.num_frames.filter(|end| *end < MAX_LENGTH);
                let length = end.map(|end| end.saturating_sub(start as u64));
                ((start - origin) as u64, length)
            }
            // Only what the first packets suggest.
            (None, Kind::Adts) => (0, None),
            (None, _) => (0, track.num_frames),
        };
        let estimate = length.or(track.num_frames);
        let codec_kind = codec_kind(params.codec);
        let mut container = Container {
            kind,
            track: track.id,
            timescale: track
                .time_base
                .map_or(u64::from(sample_rate), |base| {
                    u64::from(base.denom.get()) / u64::from(base.numer.get())
                })
                .max(1),
            origin,
            lead: match codec_kind {
                Codec::Aac => AAC_LEAD,
                Codec::Vorbis => VORBIS_LEAD,
                _ => 0,
            },
            cold: true,
            ahead: VecDeque::new(),
            reader,
        };
        if codec_kind == Codec::Aac {
            let config = params.extra_data.as_deref();
            if config
                .and_then(aac::configured)
                .unwrap_or_else(|| container.has_sbr())
            {
                return Err(other("HE-AAC"));
            }
        }
        Ok(Self {
            format: Format {
                codec: codec_kind,
                sample_rate,
                channels: params.channels.as_ref().map_or(0, Channels::count) as u16,
                bits: match codec_kind {
                    Codec::Flac | Codec::Alac | Codec::Pcm => params.bits_per_sample,
                    Codec::Mp3 | Codec::Aac | Codec::Vorbis => None,
                },
                duration: estimate.map(|length| duration(length, sample_rate)),
            },
            mix: Vec::new(),
            skip,
            length,
            decoded: 0,
            wanted: skip,
            astray: false,
            damaged: 0,
            samples: Vec::new(),
            demuxer: Demuxer::Container(container),
            codec,
        })
    }

    /// Leaves only a part of the recording: from here on everything counts from
    /// its start.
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

    /// Number of the sample `read` goes on with.
    pub fn position(&self) -> u64 {
        self.wanted - self.skip
    }

    /// Samples in the whole recording, as well as it can be told so far.
    pub fn expected(&self) -> Option<u64> {
        self.length.or_else(|| match &self.demuxer {
            Demuxer::Mp3(mp3) => Some((mp3.skip + mp3.expected()?).saturating_sub(self.skip)),
            Demuxer::Container(_) => None,
        })
    }

    /// Makes `read` go on with exactly this sample.
    pub fn seek(&mut self, sample: u64) -> Result<()> {
        let wanted = self.skip + sample.min(self.length.unwrap_or(u64::MAX - self.skip));
        if wanted == self.wanted && !self.astray {
            return Ok(());
        }
        self.astray = true;
        self.wanted = wanted;
        self.damaged = 0;
        self.codec.reset();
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

    /// Appends the next few samples, left and right in turn. False at the end.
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
                // A stretch is missing, or the container could not get to an
                // earlier place.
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

    /// Decodes a packet into `samples` and tells how many per channel.
    fn decode(&mut self) -> Result<Option<usize>> {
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
                (self.codec.decode_ref(&packet), count)
            }
            Demuxer::Container(container) => {
                let Some(packet) = container.next()? else {
                    return Ok(None);
                };
                // A damaged stretch can be left out without a word. Unless the
                // number is part of the damage.
                let rate = u64::from(self.format.sample_rate);
                let start = packet.pts.get().saturating_sub(container.origin).max(0) as u64;
                if container.timescale == rate && start < self.decoded + MAX_GAP * rate {
                    self.decoded = self.decoded.max(start);
                }
                let ticks = packet.dur.get() + packet.trim_start.get() + packet.trim_end.get();
                let count = ticks * rate / container.timescale;
                let count = count.min(MAX_PACKET);
                leads_in = mem::take(&mut container.cold) && self.format.codec == Codec::Vorbis;
                (self.codec.decode(&packet), count)
            }
        };
        match decoded {
            Ok(buffer) => {
                self.damaged = 0;
                buffer.copy_to_vec_interleaved(&mut self.samples);
                for sample in &mut self.samples {
                    // Whoever wrote it, this is damage. Filters and converters
                    // would spread it over all that comes after.
                    if !(-MAX_SAMPLE..=MAX_SAMPLE).contains(sample) {
                        *sample = 0.0;
                    }
                }
                if self.mix.len() != buffer.num_planes() {
                    self.mix = stereo_mix(&buffer);
                }
                if leads_in {
                    // The first block of Vorbis only prepares the next one. What
                    // comes out of it is not even as long as it counts for.
                    self.samples.clear();
                    return Ok(Some(count as usize));
                }
                Ok(Some(buffer.frames()))
            }
            // Damage can look like a feature the decoder does not have, but not
            // in the first packet. Silence in its place keeps the time right.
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

    fn read(&mut self) -> Result<Option<Packet>> {
        loop {
            match self.reader.next_packet() {
                Ok(Some(packet)) if packet.track_id == self.track => return Ok(Some(packet)),
                Ok(Some(_)) => {}
                Ok(None) => return Ok(None),
                Err(error) if is_end(&error) => return Ok(None),
                // Another recording begins.
                Err(Symphonia::ResetRequired) => return Ok(None),
                // What looked like a frame was none; it goes on behind that.
                Err(Symphonia::DecodeError(_)) if self.kind == Kind::Adts => {}
                Err(error) => return Err(error.into()),
            }
        }
    }

    /// Looks at the next packets, which still come in their turn. Those that are
    /// alike count as one: in silence, chance would have it the same in all.
    fn has_sbr(&mut self) -> bool {
        let mut sample: Vec<usize> = Vec::new();
        // An error comes again.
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

    /// Gets to a packet at or before `sample` and tells which sample it starts
    /// with.
    fn seek(&mut self, sample: u64, sample_rate: u32) -> Result<u64> {
        let rate = u128::from(sample_rate);
        let timescale = u128::from(self.timescale);
        let second = u64::from(sample_rate);
        self.ahead.clear();
        self.cold = true;
        // FLAC and Ogg are searched by bisecting the bytes, which fails close to
        // the end of the file and can land late. From further back it works out.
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

/// Tells the format from the first bytes and where they are: tags may come
/// before them.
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
                    // One frame, or a tag behind the last one.
                    [0, 0] | [b'T', b'A'] => {}
                    [0xff, sync] if sync & 0xf6 == 0xf0 => {}
                    _ => return Ok((Kind::Mp3, start)),
                }
                if profile >> 6 != 1 {
                    return Err(other(AAC_LC_ONLY));
                }
                Kind::Adts
            }
            // Nothing marks an MP3 file: its frames have to be looked for.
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

const AAC_LC_ONLY: &str = "AAC other than LC with up to two channels";

/// symphonia only says that something is beyond its decoders.
fn explain(error: Symphonia, params: &AudioCodecParameters) -> Error {
    match error {
        Symphonia::Unsupported(_) if params.codec == CODEC_ID_AAC => other(AAC_LC_ONLY),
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
        // The only other decoder built in.
        _ => Codec::Pcm,
    }
}

/// Whether the file ended where more was expected. What came before it plays.
fn is_end(error: &Symphonia) -> bool {
    matches!(error, Symphonia::IoError(error) if error.kind() == io::ErrorKind::UnexpectedEof)
}

pub(crate) fn duration(samples: u64, rate: u32) -> Duration {
    let nanos = u128::from(samples) * 1_000_000_000 / u128::from(rate);
    Duration::from_nanos(nanos as u64)
}

/// The sample nearest to a point in time.
pub(crate) fn sample_at(time: Duration, rate: u32) -> u64 {
    ((time.as_nanos() * u128::from(rate) + 500_000_000) / 1_000_000_000) as u64
}

/// How much of each channel goes to the left and to the right (ITU-R BS.775,
/// without the low-frequency channel).
fn stereo_mix(buffer: &GenericAudioBufferRef<'_>) -> Vec<[f32; 2]> {
    const LEFT: Position = Position::FRONT_LEFT;
    const RIGHT: Position = Position::FRONT_RIGHT;
    const HALF: f32 = std::f32::consts::FRAC_1_SQRT_2;

    let channels = buffer.spec().channels();
    let Channels::Positioned(positions) = channels else {
        // Unnamed channels: the first two are the usual pair.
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
