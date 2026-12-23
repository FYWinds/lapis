//! What runs on the output thread: it mixes the tracks that sound and shapes
//! the result. Nothing here allocates, frees, locks or waits.

mod clock;
mod equalizer;
mod fade;
mod limiter;
mod tempo;
mod voice;

use std::{
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use rtrb::{Consumer, Producer, PushError};

pub(crate) use self::{
    clock::Shared,
    equalizer::{Tuning, amplitude},
    voice::{End, Feed, Voice},
};
use self::{
    equalizer::Filters,
    fade::{Fade, Ramp},
    limiter::Limiter,
    tempo::Tempo,
    voice::Lengths,
};
pub use self::{
    equalizer::{BAND_FREQUENCIES, BANDS, Equalizer, MAX_BAND_GAIN},
    fade::Curve,
    tempo::{MAX_SPEED, MIN_SPEED},
};

/// Frames mixed at a time.
const BLOCK: usize = 128;
/// Tracks that can fade out at once. More only happen when somebody skips
/// again and again within a few milliseconds.
const FADING: usize = 4;

pub(crate) enum Command {
    /// This and nothing else, at once.
    Cut(Option<Voice>),
    /// Without this voice, should it be the current one already.
    Withdraw(u64),
    /// What comes after the current voice.
    Next(Option<Next>),
    Pause,
    Resume,
    Equalizer(Tuning),
    /// The highest amplitude that comes out.
    Ceiling(f32),
    /// Loudness correction of one voice.
    Gain {
        serial: u64,
        gain: f32,
        pace: Pace,
    },
}

/// How fast a voice that can be heard comes to another gain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pace {
    /// The user wants it that way.
    Quick,
    /// Nobody asked for it, so that nobody should notice.
    Slow,
}

pub(crate) struct Next {
    pub voice: Voice,
    pub how: Entry,
}

impl Next {
    /// Whether this one starts no matter what becomes of the one before.
    fn is_told_to_start(&self) -> bool {
        matches!(self.how, Entry::FadeNow { .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Entry {
    /// When the current voice is over, without a gap. With a `seam` this one
    /// starts with the last frames of the current one. One that `joins` is as
    /// loud as the current one at first.
    Splice { seam: bool, joins: bool },
    /// Over the last `frames` of the current voice.
    FadeAtEnd { curve: Curve, frames: u32 },
    /// As soon as it is ready.
    FadeNow { curve: Curve, frames: u32 },
}

/// What happened, for the engine. Voices go by their serial.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Notice {
    /// This voice is the current one now and can be heard.
    Started(u64),
    /// The current voice came to its end.
    Ended(u64),
    /// The current voice broke off.
    Broken(u64),
    /// The current voice has to wait for data.
    Starved(u64),
    /// It goes on.
    Flowing(u64),
}

/// The ends of the queues that lead to and from a renderer.
pub(crate) struct Lines {
    pub commands: Consumer<Command>,
    pub notices: Producer<Notice>,
    /// Voices that are done, to be freed elsewhere.
    pub retired: Producer<Voice>,
}

/// Produces the samples an output asks for.
pub struct Renderer {
    rate: u32,
    lines: Lines,
    shared: Arc<Shared>,
    current: Option<Voice>,
    /// The state of `current` the engine was told last.
    told: Option<Notice>,
    next: Option<Next>,
    /// The last current voice broke off: nothing follows until the engine says
    /// what to do.
    broken: bool,
    fading: [Option<Voice>; FADING],
    /// Of the last voice that came to its end.
    last_gain: f32,
    tempo: Tempo,
    /// Zero when paused.
    transport: Ramp,
    volume: Ramp,
    filters: Filters,
    limiter: Limiter,
    lengths: Lengths,
}

impl Renderer {
    pub(crate) fn new(
        rate: u32,
        shared: Arc<Shared>,
        tuning: &Tuning,
        ceiling: f32,
        lines: Lines,
    ) -> Self {
        Self {
            rate,
            lines,
            current: None,
            told: None,
            next: None,
            broken: false,
            fading: Default::default(),
            last_gain: 1.0,
            tempo: Tempo::new(rate),
            transport: Ramp::at(1.0),
            volume: Ramp::at(shared.volume()),
            filters: Filters::new(rate, tuning),
            limiter: Limiter::new(rate, ceiling),
            lengths: Lengths {
                edge: rate / 100,
                volume: rate / 50,
                gain: rate / 10,
                slow_gain: 2 * rate,
                joined_gain: 3 * rate,
                refill: rate as usize,
            },
            shared,
        }
    }

    /// Fills `out`, which has `channels` interleaved channels. The first frame
    /// of it will be heard after `latency`.
    pub fn render(&mut self, out: &mut [f32], channels: usize, latency: Duration) {
        self.obey();
        let before = self
            .current
            .as_ref()
            .map(|voice| (voice.serial, voice.played()));

        let mut mixed = [0.0; 2 * BLOCK];
        let mut rest = &mut *out;
        while !rest.is_empty() {
            let frames = self.block_size(rest.len() / channels);
            if frames == 0 {
                rest.fill(0.0);
                break;
            }
            let mixed = &mut mixed[..2 * frames];
            mixed.fill(0.0);
            self.block(mixed);
            let (block, later) = rest.split_at_mut(frames * channels);
            spread(mixed, block, channels);
            rest = later;
        }

        // Only what moved: while nothing plays, the last position stays.
        if let Some(voice) = &self.current
            && voice.played() > 0
            && (before != Some((voice.serial, voice.played()))
                // It may live on what was taken from the voice earlier.
                || !self.tempo.is_idle() && !self.is_halted() && voice.is_flowing())
        {
            let speed = self.tempo.speed();
            let late = self.tempo.pending() + f64::from(self.limiter.delay()) * f64::from(speed);
            let length = (out.len() / channels) as u64 * 1_000_000_000 / u64::from(self.rate);
            self.shared.clock().write(
                voice.serial,
                voice.position(self.rate, late),
                speed,
                latency.as_nanos() as i64 + length as i64,
            );
        }
    }

    /// For outputs that notice that the device ran out of samples.
    pub fn count_underrun(&self) {
        self.shared.underruns.fetch_add(1, Ordering::Relaxed);
    }

    /// Whether the next `frames` can be rendered without waiting for data.
    /// Outputs that do not run in real time go by this.
    pub fn is_ready(&mut self, frames: usize) -> bool {
        self.obey();
        let frames = self.tempo.intake(frames);
        // The next one may itself be waiting for the current one to get close to
        // its end.
        let next = self.next.as_ref().filter(|next| {
            self.current.as_ref().is_none_or(|current| {
                let reach = match next.how {
                    Entry::FadeAtEnd { frames: fade, .. } => u64::from(fade) + frames as u64,
                    _ => 0,
                };
                current.is_complete() || current.left().is_some_and(|left| left <= reach)
            })
        });
        let next = next.map(|next| &next.voice);
        self.is_halted()
            || self
                .current
                .iter()
                .chain(next)
                .all(|voice| voice.can_play(frames, self.lengths))
                // One that is cut off may never get more than it has.
                && self
                    .fading
                    .iter()
                    .flatten()
                    .all(|voice| voice.is_abandoned() || voice.can_play(frames, self.lengths))
    }

    fn is_halted(&self) -> bool {
        self.transport.value() == 0.0 && self.transport.target() == 0.0
    }

    /// Up to where the next block can go. A pause must not swallow frames, so a
    /// block ends where it takes hold.
    fn block_size(&self, wanted: usize) -> usize {
        let block = wanted.min(BLOCK);
        if self.transport.target() == 0.0 && self.transport.left() > 0 {
            block.min(self.transport.left() as usize)
        } else {
            block
        }
    }

    fn block(&mut self, out: &mut [f32]) {
        if !self.is_halted() {
            self.play(out);
            if self.transport.left() > 0 {
                scale(out, &mut self.transport);
            }
        }
        self.filters.process(out);
        let volume = self.shared.volume();
        if volume != self.volume.target() {
            self.volume.go(volume, self.lengths.volume);
        }
        scale(out, &mut self.volume);
        self.limiter.process(out);
    }

    /// Mixes as much as it takes to fill `out` at the speed that is set.
    fn play(&mut self, out: &mut [f32]) {
        let mut rest = out;
        while !rest.is_empty() {
            if self.tempo.is_idle() {
                self.mix(rest);
                return;
            }
            let missing = self.tempo.missing().min(BLOCK);
            if missing > 0 {
                let mut input = [0.0; 2 * BLOCK];
                let input = &mut input[..2 * missing];
                self.mix(input);
                self.tempo.write(input);
            } else {
                let frames = self.tempo.read(rest);
                rest = &mut rest[2 * frames..];
            }
        }
    }

    fn mix(&mut self, out: &mut [f32]) {
        self.cross_over();

        for slot in &mut self.fading {
            if let Some(voice) = slot {
                voice.mix(out, false, self.lengths);
                // One that runs dry is not waited for: it would come back in the
                // middle of something else.
                if voice.fade.is_silent() || voice.is_over() || !voice.is_flowing() {
                    retire(&mut self.lines.retired, slot.take());
                }
            }
        }

        let mut done = 0;
        while let Some(voice) = &mut self.current {
            let spliced = self.next.as_ref().is_some_and(|next| {
                matches!(next.how, Entry::Splice { seam: true, .. }) && next.voice.is_ready()
            });
            done += voice.mix(&mut out[2 * done..], spliced, self.lengths);
            self.report();
            let over = self.current.as_ref().is_some_and(|voice| voice.is_over());
            if !over {
                return;
            }
            let voice = self.current.take();
            if let Some(voice) = &voice {
                self.last_gain = voice.gain.value();
                let broken = voice.is_broken();
                self.broken = broken && !self.next.as_ref().is_some_and(Next::is_told_to_start);
                let notice = if broken {
                    Notice::Broken(voice.serial)
                } else {
                    Notice::Ended(voice.serial)
                };
                tell(&mut self.lines.notices, notice);
            }
            retire(&mut self.lines.retired, voice);
            // Goes on in the same block, right after the last frame.
            self.follow();
        }
        self.follow();
    }

    /// Makes the next voice the current one when there is none.
    fn follow(&mut self) {
        if self.current.is_some() || self.broken {
            return;
        }
        let Some(mut next) = self.next.take_if(|next| next.voice.is_ready()) else {
            return;
        };
        match next.how {
            Entry::FadeAtEnd { curve, frames } | Entry::FadeNow { curve, frames } => {
                // It comes late: the one before is on its way out already.
                let fading = self.fading.iter().flatten().map(|voice| voice.fade.left());
                next.voice.fade = Fade::rising(curve, frames.min(fading.max().unwrap_or(0)));
            }
            Entry::Splice { joins: true, .. } => {
                let own = next.voice.gain.target();
                next.voice.gain = Ramp::at(self.last_gain);
                next.voice.gain.go(own, self.lengths.joined_gain);
            }
            Entry::Splice { joins: false, .. } => {}
        }
        self.current = Some(next.voice);
    }

    /// Starts a crossfade if it is time.
    fn cross_over(&mut self) {
        let Some(current) = &self.current else {
            return;
        };
        let left = current.left();
        let broken = current.is_broken();
        let Some(next) = self.next.take_if(|next| {
            let due = match next.how {
                Entry::Splice { .. } => false,
                Entry::FadeAtEnd { frames, .. } => {
                    !broken && left.is_some_and(|left| left <= u64::from(frames))
                }
                Entry::FadeNow { .. } => true,
            };
            due && next.voice.is_ready()
        }) else {
            return;
        };
        let (Entry::FadeAtEnd { curve, frames } | Entry::FadeNow { curve, frames }) = next.how
        else {
            return;
        };
        let frames = left.map_or(frames, |left| left.min(u64::from(frames)) as u32);
        let mut voice = next.voice;
        voice.fade = Fade::rising(curve, frames);
        let mut current = self.current.replace(voice);
        if let Some(current) = &mut current {
            current.fade = current.fade.falling(curve, frames);
        }
        self.let_fade(current);
    }

    fn let_fade(&mut self, voice: Option<Voice>) {
        match self.fading.iter_mut().find(|slot| slot.is_none()) {
            Some(slot) => *slot = voice,
            None => retire(&mut self.lines.retired, voice),
        }
    }

    fn report(&mut self) {
        let Some(voice) = &self.current else {
            return;
        };
        let serial = voice.serial;
        let known = match self.told {
            Some(Notice::Started(told) | Notice::Flowing(told)) if told == serial => Some(true),
            Some(Notice::Starved(told)) if told == serial => Some(false),
            _ => None,
        };
        let notice = match (known, voice.is_flowing()) {
            (None, _) if voice.played() > 0 => Notice::Started(serial),
            (Some(false), true) => Notice::Flowing(serial),
            (Some(true), false) if !voice.is_over() => {
                self.shared.starved.fetch_add(1, Ordering::Relaxed);
                Notice::Starved(serial)
            }
            _ => return,
        };
        self.told = Some(notice);
        tell(&mut self.lines.notices, notice);
    }

    fn obey(&mut self) {
        self.tempo.set_speed(self.shared.speed());
        while let Ok(command) = self.lines.commands.pop() {
            match command {
                Command::Cut(voice) => self.cut(voice),
                Command::Withdraw(serial) => {
                    self.broken = false;
                    if let Some(mut voice) = self.current.take_if(|voice| voice.serial == serial) {
                        voice.fade = voice.fade.falling(Curve::Linear, self.lengths.edge);
                        self.let_fade(Some(voice));
                    }
                }
                Command::Next(next) => {
                    if next.as_ref().is_some_and(Next::is_told_to_start) {
                        self.broken = false;
                    }
                    let old = std::mem::replace(&mut self.next, next);
                    retire(&mut self.lines.retired, old.map(|next| next.voice));
                }
                Command::Pause => self.transport.go(0.0, self.lengths.edge),
                Command::Resume => self.transport.go(1.0, self.lengths.edge),
                Command::Equalizer(tuning) => self.filters.set(&tuning),
                Command::Ceiling(ceiling) => self.limiter.set_ceiling(ceiling),
                Command::Gain { serial, gain, pace } => {
                    let next = self.next.as_mut().map(|next| &mut next.voice);
                    let mut voices = self.current.iter_mut().chain(next);
                    if let Some(voice) = voices.find(|voice| voice.serial == serial) {
                        let frames = match pace {
                            _ if voice.played() == 0 => 0,
                            Pace::Quick => self.lengths.gain,
                            Pace::Slow => self.lengths.slow_gain,
                        };
                        voice.gain.go(gain, frames);
                    }
                }
            }
        }
    }

    fn cut(&mut self, voice: Option<Voice>) {
        let next = self.next.take().map(|next| next.voice);
        retire(&mut self.lines.retired, next);
        self.broken = false;
        let old = std::mem::replace(&mut self.current, voice);
        self.let_fade(old);
        let halted = self.is_halted();
        for slot in &mut self.fading {
            // Paused, there is nothing to hear and nothing to fade.
            if halted {
                retire(&mut self.lines.retired, slot.take());
            } else if let Some(voice) = slot {
                voice.fade = voice.fade.falling(Curve::Linear, self.lengths.edge);
            }
        }
    }
}

fn scale(frames: &mut [f32], gain: &mut Ramp) {
    for frame in frames.as_chunks_mut::<2>().0 {
        let gain = gain.next();
        frame[0] *= gain;
        frame[1] *= gain;
    }
}

/// From stereo to however many channels the device has: the rest stays silent.
fn spread(stereo: &[f32], out: &mut [f32], channels: usize) {
    if channels == 2 {
        out.copy_from_slice(stereo);
        return;
    }
    let (stereo, _) = stereo.as_chunks::<2>();
    for (frame, out) in stereo.iter().zip(out.chunks_exact_mut(channels)) {
        if let [mono] = out {
            *mono = (frame[0] + frame[1]) / 2.0;
        } else {
            out[..2].copy_from_slice(frame);
            out[2..].fill(0.0);
        }
    }
}

fn retire(retired: &mut Producer<Voice>, voice: Option<Voice>) {
    if let Some(voice) = voice
        && let Err(PushError::Full(voice)) = retired.push(voice)
    {
        // The engine empties the queue long before it can fill up. Should it
        // hang, leaking is better than freeing memory on this thread.
        std::mem::forget(voice);
    }
}

fn tell(notices: &mut Producer<Notice>, notice: Notice) {
    // Full only if the engine hangs, and then nobody is listening anyway.
    let _ = notices.push(notice);
}

#[cfg(test)]
mod tests;
