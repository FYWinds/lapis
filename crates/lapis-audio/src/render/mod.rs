//! The code that runs on the output thread. It mixes the active tracks and
//! processes the result. Nothing here allocates, frees, locks or blocks.

mod clock;
mod equalizer;
mod fade;
mod limiter;
mod preview;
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
    preview::Preview,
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
/// Maximum number of tracks that fade out at once. There are only more if the
/// user skips repeatedly within a few milliseconds.
const FADING: usize = 4;

pub(crate) enum Command {
    /// Immediately replaces everything with this voice.
    Cut(Option<Voice>),
    /// Removes this voice if it is already the current one.
    Withdraw(u64),
    /// Sets what comes after the current voice.
    Next(Option<Next>),
    /// With `Pace::Slow`, the music fades out and in.
    Pause(Pace),
    Resume(Pace),
    /// Plays this voice as a preview. As soon as it is ready, all others fade out
    /// and stop where they are.
    Preview(Voice),
    PausePreview(bool),
    /// Silences the other voices at once, until the preview ends.
    Hold,
    /// Removes the preview and continues with the other voices.
    EndPreview,
    Equalizer(Tuning),
    /// Sets the maximum output amplitude.
    Ceiling(f32),
    /// Sets the loudness normalization gain of one voice.
    Gain {
        serial: u64,
        gain: f32,
        pace: Pace,
    },
}

/// How fast the volume of something audible changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pace {
    /// The user changed a setting.
    Quick,
    /// The user did not cause the change and should not notice it.
    Slow,
}

pub(crate) struct Next {
    pub voice: Voice,
    pub how: Entry,
}

impl Next {
    /// Whether this voice starts regardless of what happens to the previous one.
    fn is_told_to_start(&self) -> bool {
        matches!(self.how, Entry::FadeNow { .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Entry {
    /// Starts when the current voice ends, without a gap. With `seam`, it begins
    /// with the last frames of the current voice. With `joins`, it starts with
    /// the gain of the current voice.
    Splice { seam: bool, joins: bool },
    /// Crossfades over the last `frames` of the current voice.
    FadeAtEnd { curve: Curve, frames: u32 },
    /// Crossfades as soon as the new voice is ready.
    FadeNow { curve: Curve, frames: u32 },
}

/// Notifies the engine of what happened. Voices are identified by their serial.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Notice {
    /// This voice is now the current one and is audible.
    Started(u64),
    /// The current voice played to its end.
    Ended(u64),
    /// The current voice ended early because of an error.
    Broken(u64),
    /// The current voice has to wait for data.
    Starved(u64),
    /// The current voice has enough data again.
    Flowing(u64),
    /// The same for the preview.
    Preview(u64, PreviewNotice),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PreviewNotice {
    /// It is audible, for the first time or after it ran out of data.
    Flowing,
    Starved,
    Ended,
    Broken,
}

/// The renderer's ends of the queues to and from the engine.
pub(crate) struct Lines {
    pub commands: Consumer<Command>,
    pub notices: Producer<Notice>,
    /// Finished voices, which have to be freed on another thread.
    pub retired: Producer<Voice>,
}

/// Renders the samples for an output.
pub struct Renderer {
    rate: u32,
    lines: Lines,
    shared: Arc<Shared>,
    current: Option<Voice>,
    /// The state of `current` that was last reported to the engine.
    told: Option<Notice>,
    next: Option<Next>,
    /// The last current voice ended because of an error. Nothing follows until
    /// the engine sends a command.
    broken: bool,
    fading: [Option<Voice>; FADING],
    /// The gain of the last voice that ended.
    last_gain: f32,
    tempo: Tempo,
    /// Zero when paused.
    transport: Ramp,
    preview: Preview,
    /// Zero while the other voices are silent because of `preview`.
    hold: Ramp,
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
            preview: Preview::new(),
            hold: Ramp::at(1.0),
            volume: Ramp::at(shared.volume()),
            filters: Filters::new(rate, tuning),
            limiter: Limiter::new(rate, ceiling),
            lengths: Lengths {
                edge: rate / 100,
                slow_edge: rate,
                volume: rate / 50,
                gain: rate / 10,
                slow_gain: 2 * rate,
                joined_gain: 3 * rate,
                hold: rate * 3 / 10,
                release: rate / 2,
                refill: rate as usize,
            },
            shared,
        }
    }

    /// Fills `out`, which has `channels` interleaved channels. Its first frame
    /// will be heard after `latency`.
    pub fn render(&mut self, out: &mut [f32], channels: usize, latency: Duration) {
        self.obey();
        let before = self
            .current
            .as_ref()
            .map(|voice| (voice.serial, voice.played()));
        let preview_before = self.preview.played();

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

        let length = (out.len() / channels) as u64 * 1_000_000_000 / u64::from(self.rate);
        let ahead = latency.as_nanos() as i64 + length as i64;
        // Only written if the position moved. While nothing plays, the last
        // position stays.
        if let Some(voice) = &self.current
            && voice.played() > 0
            && (before != Some((voice.serial, voice.played()))
                // `tempo` may still play what it took from the voice earlier.
                || !self.tempo.is_idle() && !self.is_halted() && voice.is_flowing())
        {
            let speed = self.tempo.speed();
            let late = self.tempo.pending() + f64::from(self.limiter.delay()) * f64::from(speed);
            let position = voice.position(self.rate, late);
            self.shared
                .clock()
                .write(voice.serial, position, speed, ahead);
        }
        if self.preview.played() != preview_before
            && let Some(voice) = self.preview.voice()
        {
            let position = voice.position(self.rate, self.limiter.delay().into());
            let clock = self.shared.preview_clock();
            clock.write(voice.serial, position, 1.0, ahead);
        }
    }

    /// Called by outputs that detect that the device ran out of samples.
    pub fn count_underrun(&self) {
        self.shared.underruns.fetch_add(1, Ordering::Relaxed);
    }

    /// Whether the next `frames` can be rendered without waiting for data.
    /// Used by outputs that do not run in real time.
    pub fn is_ready(&mut self, frames: usize) -> bool {
        self.obey();
        let preview_frames = frames;
        let frames = self.tempo.intake(frames);
        // The next voice may itself be waiting for the current one to get close
        // to its end.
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
        let is_preview_ready = self.preview.is_ready(preview_frames, self.lengths);
        let is_ready = self.is_halted()
            || self
                .current
                .iter()
                .chain(next)
                .all(|voice| voice.can_play(frames, self.lengths))
                // A voice that was cut off may never get more data.
                && self
                    .fading
                    .iter()
                    .flatten()
                    .all(|voice| voice.is_abandoned() || voice.can_play(frames, self.lengths));
        is_ready && is_preview_ready
    }

    /// Whether another track or a preview interrupts the current track as soon as
    /// it has enough data. How far the current track gets until then depends on
    /// the speed of the computer. Used by outputs that do not run in real time.
    pub fn awaits_start(&self) -> bool {
        let next = self.next.as_ref().filter(|next| next.is_told_to_start());
        let next = next.map(|next| &next.voice);
        let preview = self.preview.voice().filter(|voice| voice.played() == 0);
        next.into_iter()
            .chain(preview)
            .any(|voice| !voice.is_ready())
    }

    /// Returns how much was played since the current track or the preview started
    /// or was sought. `None` if nothing is playing, or if another track is about to
    /// replace the current one. Used by outputs that do not run in real time.
    pub fn played(&self) -> Option<Duration> {
        let is_replaced = self.next.as_ref().is_some_and(Next::is_told_to_start);
        let current = self.current.as_ref().filter(|_| !is_replaced);
        let played = self.preview.voice().or(current)?.played();
        Some(Duration::from_secs(1).mul_f64(played as f64 / f64::from(self.rate)))
    }

    fn is_halted(&self) -> bool {
        is_zero(&self.transport) || is_zero(&self.hold)
    }

    /// Returns the length of the next block. A block ends where a pause takes
    /// effect, so that the pause does not swallow any frames.
    fn block_size(&self, wanted: usize) -> usize {
        [&self.transport, &self.hold, self.preview.level()]
            .into_iter()
            .filter(|ramp| ramp.target() == 0.0 && ramp.left() > 0)
            .fold(wanted.min(BLOCK), |block, ramp| {
                block.min(ramp.left() as usize)
            })
    }

    fn block(&mut self, out: &mut [f32]) {
        if !self.is_halted() {
            self.play(out);
            if self.transport.left() > 0 {
                scale(out, &mut self.transport);
            }
            if self.hold.left() > 0 {
                scale(out, &mut self.hold);
            }
        }
        self.play_preview(out);
        self.filters.process(out);
        let volume = self.shared.volume();
        if volume != self.volume.target() {
            self.volume.go(volume, self.lengths.volume);
        }
        scale(out, &mut self.volume);
        self.limiter.process(out);
    }

    fn play_preview(&mut self, out: &mut [f32]) {
        let lines = &mut self.lines;
        match self.preview.mix(out, self.lengths, lines) {
            preview::Mixed::Nothing => {}
            preview::Mixed::Sound => self.hold(0.0, self.lengths.hold),
            preview::Mixed::End => self.hold(1.0, self.lengths.release),
        }
    }

    fn hold(&mut self, level: f32, frames: u32) {
        if self.hold.target() != level {
            // While paused, there is nothing to fade.
            let is_paused = is_zero(&self.transport);
            self.hold.go(level, if is_paused { 0 } else { frames });
        }
    }

    /// Mixes as many frames as it takes to fill `out` at the current speed.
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
                // A voice that runs out of data is dropped. Otherwise it would
                // come back in the middle of something else.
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
            // The next voice continues in this block, right after the last frame.
            self.follow();
        }
        self.follow();
    }

    /// Makes the next voice the current one if there is none.
    fn follow(&mut self) {
        if self.current.is_some() || self.broken {
            return;
        }
        let Some(mut next) = self.next.take_if(|next| next.voice.is_ready()) else {
            return;
        };
        match next.how {
            Entry::FadeAtEnd { curve, frames } | Entry::FadeNow { curve, frames } => {
                // The voice is late: the previous one is already fading out.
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

    /// Starts a crossfade if one is due.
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
                Command::Pause(pace) => self.transport.go(0.0, self.transport_length(pace)),
                Command::Resume(pace) => {
                    if pace == Pace::Slow && self.current.is_none() {
                        // The output was closed during the pause, and this is a
                        // new renderer.
                        self.transport = Ramp::at(0.0);
                    }
                    self.transport.go(1.0, self.transport_length(pace));
                }
                Command::Preview(voice) => {
                    self.preview.start(voice, self.lengths, &mut self.lines);
                }
                Command::Hold => self.hold = Ramp::at(0.0),
                Command::PausePreview(is_paused) => {
                    self.preview.pause(is_paused, self.lengths);
                }
                Command::EndPreview => {
                    self.preview.end(self.lengths, &mut self.lines);
                    self.hold(1.0, self.lengths.release);
                }
                Command::Equalizer(tuning) => self.filters.set(&tuning),
                Command::Ceiling(ceiling) => self.limiter.set_ceiling(ceiling),
                Command::Gain { serial, gain, pace } => {
                    let next = self.next.as_mut().map(|next| &mut next.voice);
                    let voices = self.current.iter_mut().chain(next);
                    let mut voices = voices.chain(self.preview.voice_mut());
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

    fn transport_length(&self, pace: Pace) -> u32 {
        match pace {
            // Nothing is heard, and the ramp would not advance.
            _ if is_zero(&self.hold) => 0,
            Pace::Quick => self.lengths.edge,
            Pace::Slow => self.lengths.slow_edge,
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
            // While paused, nothing is audible and no fade is needed.
            if halted {
                retire(&mut self.lines.retired, slot.take());
            } else if let Some(voice) = slot {
                voice.fade = voice.fade.falling(Curve::Linear, self.lengths.edge);
            }
        }
    }
}

/// Whether the value is zero and stays there.
fn is_zero(ramp: &Ramp) -> bool {
    ramp.value() == 0.0 && ramp.target() == 0.0
}

fn scale(frames: &mut [f32], gain: &mut Ramp) {
    for frame in frames.as_chunks_mut::<2>().0 {
        let gain = gain.next();
        frame[0] *= gain;
        frame[1] *= gain;
    }
}

/// Converts stereo to the channel count of the device. Additional channels stay
/// silent.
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
        // The engine empties the queue long before it can fill up. If the engine
        // hangs, leaking memory is better than freeing it on this thread.
        std::mem::forget(voice);
    }
}

fn tell(notices: &mut Producer<Notice>, notice: Notice) {
    // Only full if the engine hangs, and then nothing reads the notices anyway.
    let _ = notices.push(notice);
}

#[cfg(test)]
mod tests;
