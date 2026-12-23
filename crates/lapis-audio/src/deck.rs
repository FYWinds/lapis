//! One opened track with a thread of its own that decodes it into a ring.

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

/// How much a ring holds.
pub(crate) const RING: Duration = Duration::from_secs(2);
/// What is left in the ring when the next track takes over the resampler. The
/// later, the longer the next track can still be changed.
const HAND_OVER: Duration = Duration::from_millis(500);

/// To decode from a position on.
pub(crate) struct Job {
    pub serial: u64,
    pub from: Duration,
    /// Sample rate of the output.
    pub rate: u32,
    pub ring: Producer<f32>,
    pub feed: Arc<Feed>,
    pub shared: Arc<Shared>,
    /// The track before, to go on from without a seam.
    pub after: Option<Arc<Seam>>,
}

pub(crate) enum DeckEvent {
    Opened(Format),
    /// `serial` is the job it happened in, if there was one already. What was
    /// decoded before still plays.
    Failed {
        serial: Option<u64>,
        error: Error,
    },
}

/// Hands the resampler of one track to the next.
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
    /// Raised when there is a new job or the deck is gone. Only changed
    /// together with `orders`: raised for a job that was taken already, it
    /// would make the thread drop that job.
    interrupt: Arc<Interrupt>,
    orders: Mutex<Orders>,
}

#[derive(Default)]
struct Orders {
    job: Option<Job>,
    /// Who gets the resampler at the end.
    heir: Option<Arc<Seam>>,
    /// It is too late to name an heir.
    settled: bool,
    /// The deck is gone.
    closed: bool,
}

impl Mailbox {
    fn orders(&self) -> MutexGuard<'_, Orders> {
        lock(&self.orders)
    }
}

/// Every value behind these locks is valid at any time.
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
                // The decoders are not ours, and files come from anywhere. A
                // thread that is gone without a word would be waited for.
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

    /// Drops whatever the deck was doing. Only after it was opened.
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

    /// Makes the deck look again at how long it can wait.
    pub fn hurry(&self) {
        self.thread.unpark();
    }

    /// Makes the end of this track lead over into another one, which gets the
    /// seam with its job. `None` when the end has been dealt with already.
    pub fn continue_with(&self) -> Option<Arc<Seam>> {
        let mut orders = self.mailbox.orders();
        if orders.settled {
            return None;
        }
        let seam = Arc::new(Seam::default());
        orders.heir = Some(seam.clone());
        Some(seam)
    }

    /// Takes `continue_with` back.
    pub fn end_alone(&self) {
        self.mailbox.orders().heir = None;
    }
}

impl Drop for Deck {
    fn drop(&mut self) {
        // The thread ends on its own; waiting for it could mean waiting for
        // the source.
        let mut orders = self.mailbox.orders();
        orders.closed = true;
        self.mailbox.interrupt.raise();
        drop(orders);
        self.thread.unpark();
    }
}

/// Why a job was not finished.
enum Stop {
    /// Nobody wants it any more.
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
            // Reading fails when it is interrupted, too.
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
        // Every time, because an estimate can turn out to be worth nothing.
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
        // Closed first: the next ring must not be found ready while this one
        // still seems to have more to come.
        job.feed.close(End::Continued);
        seam.pass(resampler);
    } else {
        resampler.finish(&mut converted);
        write(mailbox, &mut job, &converted)?;
        job.feed.close(End::Closed);
    }
    Ok(())
}

/// Names the heir for good.
fn settle(mailbox: &Mailbox) -> Option<Arc<Seam>> {
    let mut orders = mailbox.orders();
    orders.settled = true;
    orders.heir.take()
}

/// Puts everything into the ring, waiting for room.
fn write(mailbox: &Mailbox, job: &mut Job, samples: &[f32]) -> Result<(), Stop> {
    let mut rest = samples;
    loop {
        // Before the look at the ring, which is played on meanwhile.
        let now = job.shared.time().now();
        (_, rest) = job.ring.push_partial_slice(rest);
        if rest.is_empty() {
            return Ok(());
        }
        // Paused, the ring stays full; the engine closes the output soon, and
        // then this waits without a timer.
        pause(mailbox, job, now + lasts(job, RING / 4))?;
    }
}

/// How long it takes to play what takes `time` at normal speed.
fn lasts(job: &Job, time: Duration) -> Duration {
    time.div_f32(job.shared.speed())
}

/// Waits until only the last bit is left in the ring.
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
        // A voice that ran dry would wait for more, and this for the voice.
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

    /// Both jobs come close together; which part of the thread's work they
    /// meet is up to chance, so there are many of them.
    #[test]
    fn the_last_of_two_jobs_is_never_lost() {
        let source = Memory::complete(wav(8000, &tone(500.0, 8000, 0.5, 0, 400)));
        let (sender, events) = channel();
        let deck = Deck::open(source, Part::default(), move |event| {
            let _ = sender.send(matches!(event, DeckEvent::Opened(_)));
        })
        .unwrap();
        assert!(events.recv().unwrap());
        let shared = Arc::new(Shared::new(MadeUpTime::new()));
        for round in 0..5_000 {
            let start = |serial| {
                let (ring, samples) = rtrb::RingBuffer::new(2 * 8000);
                deck.start(Job {
                    serial,
                    from: Duration::ZERO,
                    rate: 8000,
                    ring,
                    feed: Arc::new(Feed::new()),
                    shared: shared.clone(),
                    after: None,
                });
                samples
            };
            let _first = start(0);
            for _ in 0..round % 400 {
                std::hint::spin_loop();
            }
            let samples = start(1);
            // The ring does not tell when something comes in.
            until(|| !samples.is_empty());
        }
    }
}
