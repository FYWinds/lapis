use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
};

use rtrb::Consumer;

use super::fade::{Fade, Ramp};

/// What the thread that fills a ring reports about it.
pub(crate) struct Feed {
    end: AtomicU8,
    /// Total number of frames that go through the ring.
    total: AtomicU64,
    /// Frames at the start that still belong to the previous track.
    lead: AtomicU64,
    gathered: AtomicBool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum End {
    /// More data will follow.
    Open = 0,
    /// The ring contains all remaining frames.
    Closed = 1,
    /// Same as `Closed`, but the last few frames are at the start of the next
    /// ring.
    Continued = 2,
    /// The ring contains all frames that could be read before an error.
    Broken = 3,
}

impl Feed {
    pub fn new() -> Self {
        Self {
            end: AtomicU8::new(End::Open as u8),
            total: AtomicU64::new(u64::MAX),
            lead: AtomicU64::new(0),
            gathered: AtomicBool::new(false),
        }
    }

    pub fn set_total(&self, frames: Option<u64>) {
        self.total
            .store(frames.unwrap_or(u64::MAX), Ordering::Relaxed);
    }

    pub fn set_lead(&self, frames: u64) {
        self.lead.store(frames, Ordering::Relaxed);
    }

    /// Must be called when there is no more data to wait for: the rest of the
    /// track is in the ring, except for a small part that is added at the end.
    pub fn set_gathered(&self) {
        self.gathered.store(true, Ordering::Release);
    }

    fn is_gathered(&self) -> bool {
        self.gathered.load(Ordering::Acquire)
    }

    /// Must be called after the last frame was written.
    pub fn close(&self, end: End) {
        self.end.store(end as u8, Ordering::Release);
    }

    fn end(&self) -> End {
        match self.end.load(Ordering::Acquire) {
            0 => End::Open,
            1 => End::Closed,
            2 => End::Continued,
            _ => End::Broken,
        }
    }
}

/// One track from a certain position on, as the mixer sees it.
pub(crate) struct Voice {
    pub serial: u64,
    samples: Consumer<f32>,
    feed: Arc<Feed>,
    /// The loudness normalization gain.
    pub(super) gain: Ramp,
    pub(super) fade: Fade,
    /// Prevents clicks when playback starts in the middle or runs out of data.
    edge: Ramp,
    flow: Flow,
    soft: bool,
    /// Frames to buffer before playback starts or continues.
    enough: usize,
    /// Position of the first frame in the track, in nanoseconds.
    start: u64,
    played: u64,
    /// The last frames are in the next ring, which was not available, so the
    /// voice faded out.
    severed: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Flow {
    Waiting,
    Flowing,
    /// The ring is about to run out of data. The voice fades out with the rest.
    Ebbing,
}

/// Durations in frames, which depend on the sample rate.
#[derive(Clone, Copy)]
pub(super) struct Lengths {
    /// A fade that only has to prevent a click.
    pub edge: u32,
    /// A fade that is meant to be heard.
    pub slow_edge: u32,
    /// A volume change, short enough to follow a slider.
    pub volume: u32,
    /// A change of the loudness normalization gain, long enough not to be
    /// noticed.
    pub gain: u32,
    /// The same if the user did not cause the change.
    pub slow_gain: u32,
    /// The change from the gain of the previous track to its own, for a track
    /// that continues the music of the previous one.
    pub joined_gain: u32,
    /// The fades of the other tracks at the start and the end of a preview.
    pub hold: u32,
    pub release: u32,
    /// Data to buffer before playback continues after running out of data.
    pub refill: usize,
}

impl Voice {
    /// `enough` is the number of frames to buffer before playback starts.
    pub fn new(
        serial: u64,
        samples: Consumer<f32>,
        feed: Arc<Feed>,
        gain: f32,
        start: u64,
        enough: usize,
    ) -> Self {
        Self {
            serial,
            samples,
            feed,
            gain: Ramp::at(gain),
            fade: Fade::NONE,
            edge: Ramp::at(1.0),
            flow: Flow::Waiting,
            soft: start > 0,
            enough,
            start,
            played: 0,
            severed: false,
        }
    }

    fn buffered(&self) -> usize {
        self.samples.slots() / 2
    }

    /// Whether there is enough data to continue, or no point in waiting for more.
    pub fn is_ready(&self) -> bool {
        self.feed.end() != End::Open || self.feed.is_gathered() || self.buffered() >= self.enough
    }

    pub fn is_flowing(&self) -> bool {
        self.flow != Flow::Waiting
    }

    /// Whether `frames` frames can be rendered without waiting for data.
    pub(super) fn can_play(&self, frames: usize, lengths: Lengths) -> bool {
        self.feed.end() != End::Open
            || self.is_ready() && self.buffered() >= frames + lengths.edge as usize
    }

    /// Whether the ring contains everything that is left to play.
    pub fn is_complete(&self) -> bool {
        self.feed.end() != End::Open
    }

    /// Whether nothing more will be played.
    pub fn is_over(&self) -> bool {
        self.severed || self.feed.end() != End::Open && self.buffered() == 0
    }

    /// Whether the voice ends early because the rest could not be read.
    pub fn is_broken(&self) -> bool {
        self.feed.end() == End::Broken
    }

    /// Whether the thread that fills the ring is gone, so waiting is pointless.
    pub(super) fn is_abandoned(&self) -> bool {
        self.samples.is_abandoned()
    }

    pub fn played(&self) -> u64 {
        self.played
    }

    /// Returns the number of frames until the end, if known.
    pub fn left(&self) -> Option<u64> {
        let total = self.feed.total.load(Ordering::Relaxed);
        (total != u64::MAX).then(|| total.saturating_sub(self.played))
    }

    /// Returns the position in the track, in nanoseconds, of the frame that is
    /// `late` frames before the next one. Negative while the end of the previous
    /// track is still playing.
    pub fn position(&self, rate: u32, late: f64) -> i64 {
        let lead = self.feed.lead.load(Ordering::Relaxed);
        let frames = (self.played as i64 - lead as i64) as f64 - late;
        self.start as i64 + (frames * 1e9 / f64::from(rate)) as i64
    }

    /// Adds the next frames to `out` and returns their number. `spliced` is
    /// whether the next ring is ready to follow without a gap.
    pub(super) fn mix(&mut self, out: &mut [f32], spliced: bool, lengths: Lengths) -> usize {
        if self.flow == Flow::Waiting {
            if !self.is_ready() {
                return 0;
            }
            self.flow = Flow::Flowing;
            self.edge = Ramp::at(if self.soft { 0.0 } else { 1.0 });
            self.edge.go(1.0, if self.soft { lengths.edge } else { 0 });
            self.soft = true;
        }
        // The order matters: once the end is set, all frames are in the ring.
        let end = self.feed.end();
        let buffered = self.buffered();
        let wanted = out.len() / 2;
        let sealed = match end {
            End::Closed | End::Broken => true,
            End::Continued => spliced,
            End::Open => false,
        };
        if self.flow == Flow::Flowing && !sealed && buffered < wanted + lengths.edge as usize {
            self.flow = Flow::Ebbing;
            self.edge.go(0.0, lengths.edge.min(buffered as u32));
        }

        let mut frames = wanted.min(buffered);
        if self.flow == Flow::Ebbing {
            frames = frames.min(self.edge.left() as usize);
        }
        if let Ok(chunk) = self.samples.read_chunk(2 * frames) {
            let (first, second) = chunk.as_slices();
            for (out, sample) in out
                .as_chunks_mut::<2>()
                .0
                .iter_mut()
                .zip(first.as_chunks::<2>().0.iter().chain(second.as_chunks().0))
            {
                let gain = self.gain.next() * self.fade.next() * self.edge.next();
                out[0] += sample[0] * gain;
                out[1] += sample[1] * gain;
            }
            chunk.commit_all();
        }
        self.played += frames as u64;
        if self.flow == Flow::Ebbing && self.edge.left() == 0 {
            self.flow = Flow::Waiting;
            self.enough = lengths.refill;
            self.severed = end == End::Continued;
        }
        frames
    }
}
