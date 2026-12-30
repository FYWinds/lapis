//! An open track with its own thread, which decodes it into a ring buffer.

use std::{
    io,
    panic::{self, AssertUnwindSafe},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    thread::{self, Thread},
    time::{Duration, Instant},
};

use rtrb::Producer;

use crate::{
    Error, Format, Part,
    decode::{Decoder, sample_at},
    render::{End, Feed, Shared},
    resample::Resampler,
    source::{ByteSource, Interrupt, SourceReader},
};

/// Capacity of a ring buffer.
pub(crate) const RING: Duration = Duration::from_secs(2);
/// How much audio is left in the ring when the next track takes over the
/// resampler. A shorter time lets the next track be changed for longer.
const HAND_OVER: Duration = Duration::from_millis(500);

/// A request to decode from a position onwards.
pub(crate) struct Job {
    pub serial: u64,
    pub from: Duration,
    /// Sample rate of the output.
    pub rate: u32,
    pub ring: Producer<f32>,
    pub feed: Arc<Feed>,
    pub shared: Arc<Shared>,
    /// The previous track, if this one continues it without a gap.
    pub after: Option<Arc<Seam>>,
}

pub(crate) enum DeckEvent {
    Opened(Format),
    /// `serial` is the job that failed, or `None` if the track could not be
    /// opened or the decoder crashed. Audio decoded before that still plays.
    Failed {
        serial: Option<u64>,
        error: Error,
    },
}

/// Hands the resampler of one track over to the next.
#[derive(Default)]
pub(crate) struct Seam {
    state: Mutex<SeamState>,
}

#[derive(Default)]
struct SeamState {
    waiting: Option<Thread>,
    resampler: Option<Resampler>,
}

impl Seam {
    fn pass(&self, resampler: Resampler) {
        let mut state = lock(&self.state);
        state.resampler = Some(resampler);
        if let Some(thread) = state.waiting.take() {
            thread.unpark();
        }
    }
}

pub(crate) struct Deck {
    mailbox: Arc<Mailbox>,
    thread: Thread,
}

#[derive(Default)]
struct Mailbox {
    /// Raised when there is a new job or the deck was dropped. Only changed
    /// while `orders` is locked: if it were raised for a job that has already
    /// been taken, the thread would drop that job.
    interrupt: Arc<Interrupt>,
    orders: Mutex<Orders>,
}

#[derive(Default)]
struct Orders {
    job: Option<Job>,
    /// Receives the resampler at the end of the track.
    heir: Option<Arc<Seam>>,
    /// The end of the track has been handled, so `heir` can no longer be set.
    settled: bool,
    /// The deck was dropped.
    closed: bool,
}

impl Mailbox {
    fn orders(&self) -> MutexGuard<'_, Orders> {
        lock(&self.orders)
    }
}

/// Ignores poisoning, because the data behind these locks is always valid.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Deck {
    pub fn open(
        source: Arc<dyn ByteSource>,
        part: Part,
        report: impl Fn(DeckEvent) + Send + 'static,
    ) -> io::Result<Self> {
        let mailbox = Arc::new(Mailbox::default());
        let worker = mailbox.clone();
        let thread = thread::Builder::new()
            .name("lapis-audio deck".into())
            .spawn(move || {
                let work = || {
                    let reader = SourceReader::new(source, worker.interrupt.clone());
                    let mut decoder = Decoder::open(reader)?;
                    if part != Part::default() {
                        decoder.cut(part)?;
                    }
                    report(DeckEvent::Opened(decoder.format().clone()));
                    serve(&worker, decoder, &report);
                    Ok(())
                };
                // The decoders are third-party code and the files are
                // untrusted. If the thread panicked without reporting it, the
                // engine would keep waiting for it.
                let error = match panic::catch_unwind(AssertUnwindSafe(work)) {
                    Ok(Ok(())) => return,
                    Ok(Err(error)) => error,
                    Err(_) => Error::Damaged("the decoder crashed".into()),
                };
                report(DeckEvent::Failed {
                    serial: None,
                    error,
                });
            })?;
        Ok(Self {
            mailbox,
            thread: thread.thread().clone(),
        })
    }

    /// Replaces the current job. Must only be called after the deck has opened.
    pub fn start(&self, job: Job) {
        let mut orders = self.mailbox.orders();
        *orders = Orders {
            job: Some(job),
            ..Orders::default()
        };
        self.mailbox.interrupt.raise();
        drop(orders);
        self.thread.unpark();
    }

    /// Wakes the thread so that it recalculates how long it can wait.
    pub fn hurry(&self) {
        self.thread.unpark();
    }

    /// Lets this track continue into another one, whose job receives the
    /// returned seam. Returns `None` if the end has already been handled.
    pub fn continue_with(&self) -> Option<Arc<Seam>> {
        let mut orders = self.mailbox.orders();
        if orders.settled {
            return None;
        }
        let seam = Arc::new(Seam::default());
        orders.heir = Some(seam.clone());
        Some(seam)
    }

    /// Undoes `continue_with`.
    pub fn end_alone(&self) {
        self.mailbox.orders().heir = None;
    }
}

impl Drop for Deck {
    fn drop(&mut self) {
        // The thread exits on its own. Joining it could block on a read from
        // the source.
        let mut orders = self.mailbox.orders();
        orders.closed = true;
        self.mailbox.interrupt.raise();
        drop(orders);
        self.thread.unpark();
    }
}

/// Why a job stopped early.
enum Stop {
    /// The job was replaced, or its output is no longer needed.
    Dropped,
    Failed(Error),
}

impl From<Error> for Stop {
    fn from(error: Error) -> Self {
        Self::Failed(error)
    }
}

fn serve(mailbox: &Mailbox, mut decoder: Decoder, report: &dyn Fn(DeckEvent)) {
    loop {
        let job = loop {
            {
                let mut orders = mailbox.orders();
                mailbox.interrupt.lower();
                if orders.closed {
                    return;
                }
                if let Some(job) = orders.job.take() {
                    break job;
                }
            }
            thread::park();
        };
        let (serial, rate, feed) = (job.serial, job.rate, job.feed.clone());
        match play(mailbox, &mut decoder, job) {
            Ok(()) | Err(Stop::Dropped) => {}
            // An interrupt also makes reads fail, which is not an error.
            Err(Stop::Failed(_)) if mailbox.interrupt.is_raised() => {}
            Err(Stop::Failed(error)) => {
                report(DeckEvent::Failed {
                    serial: Some(serial),
                    error,
                });
                feed.close(End::Broken);
                if let Some(seam) = settle(mailbox) {
                    seam.pass(Resampler::new(decoder.format().sample_rate, rate));
                }
            }
        }
    }
}

fn play(mailbox: &Mailbox, decoder: &mut Decoder, mut job: Job) -> Result<(), Stop> {
    let source_rate = decoder.format().sample_rate;
    let from = sample_at(job.from, source_rate);
    decoder.seek(from)?;

    let mut decoded = Vec::new();
    let mut converted = Vec::new();
    let mut more = decoder.read(&mut decoded)?;
    let mut resampler = match job.after.take() {
        Some(seam) => {
            let mut before = receive(mailbox, &seam)?;
            if before.source_rate() != source_rate {
                before.finish(&mut converted);
                job.feed.set_lead(converted.len() as u64 / 2);
                Resampler::new(source_rate, job.rate)
            } else {
                job.feed.set_lead(before.yields(0));
                before
            }
        }
        None => Resampler::new(source_rate, job.rate),
    };
    let mut total = 0;
    loop {
        resampler.push(&decoded, &mut converted);
        decoded.clear();
        total += converted.len() as u64 / 2;
        // Updated every time, because an estimate can turn out to be wrong.
        let left = decoder
            .expected()
            .map(|expected| expected.saturating_sub(decoder.position()));
        job.feed
            .set_total(left.map(|left| total + resampler.yields(left)));
        write(mailbox, &mut job, &converted)?;
        converted.clear();
        if !more {
            break;
        }
        more = decoder.read(&mut decoded)?;
    }
    job.feed.set_total(Some(total + resampler.yields(0)));

    drain(mailbox, &job)?;
    if let Some(seam) = settle(mailbox) {
        // Close this ring first. Otherwise the next ring could be ready while
        // this one still seems to be waiting for more data.
        job.feed.close(End::Continued);
        seam.pass(resampler);
    } else {
        resampler.finish(&mut converted);
        write(mailbox, &mut job, &converted)?;
        job.feed.close(End::Closed);
    }
    Ok(())
}

/// Takes the heir and prevents a new one from being set.
fn settle(mailbox: &Mailbox) -> Option<Arc<Seam>> {
    let mut orders = mailbox.orders();
    orders.settled = true;
    orders.heir.take()
}

/// Writes all samples to the ring, waiting for free space if necessary.
fn write(mailbox: &Mailbox, job: &mut Job, samples: &[f32]) -> Result<(), Stop> {
    let mut rest = samples;
    loop {
        // Read before checking the ring, because playback continues meanwhile.
        let now = job.shared.time().now();
        (_, rest) = job.ring.push_partial_slice(rest);
        if rest.is_empty() {
            return Ok(());
        }
        // While paused, the ring stays full. The engine soon closes the output,
        // and from then on this waits without a timeout.
        pause(mailbox, job, now + lasts(job, RING / 4))?;
    }
}

/// Returns how long it takes to play `time` of audio at the current speed.
fn lasts(job: &Job, time: Duration) -> Duration {
    time.div_f32(job.shared.speed())
}

/// Waits until only `HAND_OVER` of audio is left in the ring.
fn drain(mailbox: &Mailbox, job: &Job) -> Result<(), Stop> {
    loop {
        let now = job.shared.time().now();
        let frames = (job.ring.buffer().capacity() - job.ring.slots()) as u64 / 2;
        let buffered = lasts(job, Duration::from_secs(frames) / job.rate);
        let Some(wait) = buffered
            .checked_sub(HAND_OVER)
            .filter(|wait| !wait.is_zero())
        else {
            return Ok(());
        };
        // Otherwise a voice that ran out of data would wait for more, while
        // this thread waits for the voice to play.
        job.feed.set_gathered();
        pause(mailbox, job, now + wait.max(Duration::from_millis(10)))?;
    }
}

fn pause(mailbox: &Mailbox, job: &Job, until: Instant) -> Result<(), Stop> {
    if mailbox.interrupt.is_raised() || job.ring.is_abandoned() {
        return Err(Stop::Dropped);
    }
    job.shared.time().park(until);
    if mailbox.interrupt.is_raised() {
        return Err(Stop::Dropped);
    }
    Ok(())
}

fn receive(mailbox: &Mailbox, seam: &Seam) -> Result<Resampler, Stop> {
    loop {
        {
            let mut state = lock(&seam.state);
            if let Some(resampler) = state.resampler.take() {
                return Ok(resampler);
            }
            state.waiting = Some(thread::current());
        }
        if mailbox.interrupt.is_raised() {
            return Err(Stop::Dropped);
        }
        thread::park();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;

    use super::*;
    use crate::testing::{MadeUpTime, Memory, tone, until, wav};

    #[test]
    fn a_new_job_interrupts_the_old_one_wherever_that_waits() {
        const RATE: u32 = 8000;
        let file = wav(RATE, &tone(500.0, RATE, 0.5, 0, 4 * RATE as usize));
        let there = file.len() / 2;
        let source = Memory::partial(file, there);
        let (sender, events) = channel();
        let deck = Deck::open(source.clone(), Part::default(), move |event| {
            let _ = sender.send(matches!(event, DeckEvent::Opened(_)));
        })
        .unwrap();
        assert!(events.recv().unwrap());
        let time = MadeUpTime::new();
        let shared = Arc::new(Shared::new(time.clone()));
        let start = |serial, from| {
            // Room for one second.
            let (ring, samples) = rtrb::RingBuffer::new(2 * RATE as usize);
            deck.start(Job {
                serial,
                from: Duration::from_secs(from),
                rate: RATE,
                ring,
                feed: Arc::new(Feed::new()),
                shared: shared.clone(),
                after: None,
            });
            samples
        };
        // The ring does not signal when data arrives.
        let waits = source.waits();
        let _waiting_for_data = start(0, 3);
        source.until_waits(waits + 1);
        let full = start(1, 0);
        until(|| !full.is_empty());

        time.until_parked(1);
        let last = start(2, 0);
        until(|| !last.is_empty());
    }
}
