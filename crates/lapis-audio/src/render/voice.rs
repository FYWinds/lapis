use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
};

use rtrb::Consumer;

use super::fade::{Fade, Ramp};

/// What the thread that fills a ring tells about it.
pub(crate) struct Feed {
    end: AtomicU8,
    /// Frames that go through the ring in total.
    total: AtomicU64,
    /// Frames at the start that still belong to the track before.
    lead: AtomicU64,
    gathered: AtomicBool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum End {
    /// There is more to come.
    Open = 0,
    /// What is in the ring is all.
    Closed = 1,
    /// The same, but the last few frames are at the start of the next ring.
    Continued = 2,
    /// What is in the ring is all that could be read.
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

    /// To be called when nothing more is to be waited for: what is left of the
    /// track is in the ring, up to a last bit that comes with the end.
    pub fn set_gathered(&self) {
        self.gathered.store(true, Ordering::Release);
    }

    fn is_gathered(&self) -> bool {
        self.gathered.load(Ordering::Acquire)
    }

    /// To be called after the last frame was written.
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

/// One track from one position on, as the mixer sees it.
pub(crate) struct Voice {
    pub serial: u64,
    samples: Consumer<f32>,
    feed: Arc<Feed>,
    /// Loudness correction.
    pub(super) gain: Ramp,
    pub(super) fade: Fade,
    /// Keeps starting in the middle and running dry from clicking.
    edge: Ramp,
    flow: Flow,
    soft: bool,
    /// Frames to have before going on.
    enough: usize,
    /// Position in the track of the first frame, in nanoseconds.
    start: u64,
    played: u64,
    /// Its last frames are in a ring that is not there, so it faded out.
    severed: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Flow {
    Waiting,
    Flowing,
    /// The ring is about to run dry: fading out with what is left.
    Ebbing,
}

/// Lengths that depend on the sample rate, in frames.
#[derive(Clone, Copy)]
pub(super) struct Lengths {
    /// Of a fade that only has to prevent a click.
    pub edge: u32,
    /// Of the way to another volume, short enough to follow the hand.
    pub volume: u32,
    /// Of the way to another loudness of a track, long enough not to be
    /// noticed.
    pub gain: u32,
    /// The same when it changes for no reason the user knows of.
    pub slow_gain: u32,
    /// From the loudness of the track before to its own, for one that goes on
    /// where that ended.
    pub joined_gain: u32,
    /// To gather before going on after running dry.
    pub refill: usize,
}

impl Voice {
    /// `enough` is how many frames to gather before starting.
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

    /// Whether there is enough to go on with, or no use in waiting for more.
    pub fn is_ready(&self) -> bool {
        self.feed.end() != End::Open || self.feed.is_gathered() || self.buffered() >= self.enough
    }

    pub fn is_flowing(&self) -> bool {
        self.flow != Flow::Waiting
    }

    /// Whether rendering `frames` frames would not have to wait for data.
    pub(super) fn can_play(&self, frames: usize, lengths: Lengths) -> bool {
        self.feed.end() != End::Open
            || self.is_ready() && self.buffered() >= frames + lengths.edge as usize
    }

    /// Whether everything it will ever play is in the ring.
    pub fn is_complete(&self) -> bool {
        self.feed.end() != End::Open
    }

    /// Whether nothing more will come.
    pub fn is_over(&self) -> bool {
        self.severed || self.feed.end() != End::Open && self.buffered() == 0
    }

    /// Whether it ends where it does because the rest cannot be read.
    pub fn is_broken(&self) -> bool {
        self.feed.end() == End::Broken
    }

    /// Whether whoever fills the ring has left, so that waiting is of no use.
    pub(super) fn is_abandoned(&self) -> bool {
        self.samples.is_abandoned()
    }

    pub fn played(&self) -> u64 {
        self.played
    }

    /// Frames until the end, if known.
    pub fn left(&self) -> Option<u64> {
        let total = self.feed.total.load(Ordering::Relaxed);
        (total != u64::MAX).then(|| total.saturating_sub(self.played))
    }

    /// Position in the track of the frame that is `late` frames before the next
    /// one, in nanoseconds. Negative while the end of the track before is still
    /// playing.
    pub fn position(&self, rate: u32, late: f64) -> i64 {
        let lead = self.feed.lead.load(Ordering::Relaxed);
        let frames = (self.played as i64 - lead as i64) as f64 - late;
        self.start as i64 + (frames * 1e9 / f64::from(rate)) as i64
    }

    /// Adds the next frames to `out` and tells how many there were. `spliced`
    /// is whether the next ring is there to follow without a seam.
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
        // In this order: once the end is announced, all of it is in the ring.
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
