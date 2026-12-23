//! Audio files that are played while they load.

use std::{
    io,
    ops::Range,
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError},
    task::{Context, Poll, Waker},
    time::{Duration, Instant},
};

use event_listener::Event;
use futures_lite::{StreamExt, future};
use lapis_audio::ByteSource;
use lapis_model::{
    AudioRequest, Error, ErrorKind, Media, MediaRequest, Playback, Purpose, Result, Scene,
};

use crate::{
    cache::Entry,
    clock::Clock,
    data::Data,
    fetch::{Question, Recent},
};

/// A reader this far ahead gets there sooner by waiting than by asking again.
const SOON: u64 = 256 * 1024;
/// A transfer that breaks off is taken up again this many times in a row.
const RETRIES: u32 = 3;
const RETRY: Duration = Duration::from_millis(500);
/// Bytes after which a transfer counts as having worked.
const STEADY: u64 = 256 * 1024;
/// There may be this many new addresses within `REFRESH_SPAN`.
const REFRESHES: usize = 3;
const REFRESH_SPAN: Duration = Duration::from_secs(180);
const REFRESH_WAIT: Duration = Duration::from_secs(3);

/// The part of a file that is there, and the reader's side of it.
pub(crate) struct Download {
    size: u64,
    pub data: Data,
    state: Mutex<State>,
    /// There may be something else to load now.
    look: Event,
    /// Holds the file in the cache once it is part of it.
    pub kept: OnceLock<Arc<Entry>>,
}

struct State {
    /// What is there: in order and not touching.
    have: Vec<Range<u64>>,
    /// Where the reader is.
    reading: u64,
    /// The reader needs the byte at `reading`, which is not there.
    waiting: bool,
    /// More than one for a moment, when one reader takes over from another.
    readers: Vec<Waker>,
    /// Nothing is loaded ahead beyond this.
    limit: u64,
    purpose: Purpose,
    failed: Option<Error>,
}

impl State {
    /// The first part that is missing at `from` or after it.
    fn gap(&self, from: u64, size: u64) -> Option<Range<u64>> {
        let mut start = from;
        for there in &self.have {
            if there.start > start {
                return Some(start..there.start);
            }
            start = start.max(there.end);
        }
        (start < size).then_some(start..size)
    }

    fn insert(&mut self, new: Range<u64>) {
        let first = self.have.partition_point(|there| there.end < new.start);
        let last = self.have.partition_point(|there| there.start <= new.end);
        let merged = self.have[first..last].iter().fold(new, |all, there| {
            all.start.min(there.start)..all.end.max(there.end)
        });
        self.have.splice(first..last, [merged]);
    }

    fn wake(&mut self) {
        self.readers.drain(..).for_each(Waker::wake);
    }
}

impl Download {
    pub fn new(size: u64, data: Data) -> Arc<Self> {
        Arc::new(Self {
            size,
            data,
            state: Mutex::new(State {
                have: Vec::new(),
                reading: 0,
                waiting: false,
                readers: Vec::new(),
                limit: 0,
                purpose: Purpose::Preload,
                failed: None,
            }),
            look: Event::new(),
            kept: OnceLock::new(),
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // Nothing that can panic runs in the middle of a change.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Lets the loader go on up to `limit`. What the reader waits for is
    /// loaded in any case.
    pub fn allow(&self, limit: u64, purpose: Purpose) {
        let mut state = self.state();
        state.limit = limit.min(self.size);
        state.purpose = purpose;
        drop(state);
        self.look.notify(usize::MAX);
    }

    pub fn is_complete(&self) -> bool {
        self.state().gap(0, self.size).is_none()
    }

    /// Whether the reader needs something that is not there.
    pub fn is_waited_for(&self) -> bool {
        self.state().waiting
    }

    /// The part that is there around a position; empty if that is not.
    pub fn buffered(&self, at: u64) -> Range<u64> {
        let state = self.state();
        let around = state.have.iter().find(|there| there.contains(&at));
        around.cloned().unwrap_or(at..at)
    }

    /// What to load next, waiting until there is something. `None` when all of
    /// it is there.
    async fn wanted(&self) -> Option<(Range<u64>, Purpose)> {
        loop {
            let look = self.look.listen();
            {
                let state = self.state();
                state.gap(0, self.size)?;
                let ahead = state.gap(state.reading, self.size).and_then(|gap| {
                    let limit = if state.waiting {
                        state.limit.max(state.reading + SOON)
                    } else {
                        state.limit
                    };
                    let end = gap.end.min(limit);
                    (gap.start < end).then_some(gap.start..end)
                });
                // What a jump left out makes the file complete.
                let behind = || state.gap(0, self.size).filter(|_| state.limit == self.size);
                if let Some(range) = ahead.or_else(behind) {
                    return Some((range, state.purpose));
                }
            }
            look.await;
        }
    }

    /// Waits until the reader needs something that a transfer that has come to
    /// `at` will not reach soon.
    async fn strayed(&self, at: u64) {
        loop {
            let look = self.look.listen();
            {
                let state = self.state();
                if state.waiting && !(at..=at + SOON).contains(&state.reading) {
                    return;
                }
            }
            look.await;
        }
    }

    async fn needed(&self) {
        loop {
            let look = self.look.listen();
            if self.is_waited_for() {
                return;
            }
            look.await;
        }
    }

    fn write(&self, at: u64, bytes: &[u8]) -> io::Result<()> {
        self.data.write_at(at, bytes)?;
        let mut state = self.state();
        state.insert(at..at + bytes.len() as u64);
        // The reader may take its time to come back. Until then it must not
        // look as if it waited behind the transfer, which would end it.
        let reading = state.reading;
        if state.have.iter().any(|there| there.contains(&reading)) {
            state.waiting = false;
        }
        state.wake();
        Ok(())
    }

    fn fail(&self, error: Error) {
        let mut state = self.state();
        state.failed = Some(error);
        state.wake();
    }

    /// Makes up for a failure: what is missing is loaded after all.
    pub fn revive(&self) {
        self.state().failed = None;
        self.look.notify(usize::MAX);
    }

    async fn revived(&self) {
        loop {
            let look = self.look.listen();
            if self.state().failed.is_none() {
                return;
            }
            look.await;
        }
    }
}

impl ByteSource for Download {
    fn size(&self) -> u64 {
        self.size
    }

    fn poll_read_at(
        &self,
        cx: &mut Context<'_>,
        offset: u64,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        if offset >= self.size {
            return Poll::Ready(Ok(0));
        }
        let mut state = self.state();
        state.reading = offset;
        let there = state.have.iter().find(|there| there.contains(&offset));
        if let Some(end) = there.map(|there| there.end) {
            state.waiting = false;
            state.reading = end.min(offset + buf.len() as u64);
            let count = (state.reading - offset) as usize;
            drop(state);
            return Poll::Ready(self.data.read_at(offset, &mut buf[..count]));
        }
        if let Some(error) = &state.failed {
            return Poll::Ready(Err(io::Error::other(error.clone())));
        }
        state.waiting = true;
        if !state.readers.iter().any(|w| w.will_wake(cx.waker())) {
            state.readers.push(cx.waker().clone());
        }
        drop(state);
        self.look.notify(usize::MAX);
        Poll::Pending
    }
}

/// Loads a file.
pub(crate) struct Loader {
    pub download: Arc<Download>,
    pub backend: Arc<dyn Playback>,
    pub clock: Arc<dyn Clock>,
    pub recent: Arc<Recent>,
    pub media: Media,
    /// What `media` is the answer to.
    pub question: Question,
    pub duration: Duration,
    /// When new addresses were asked for.
    pub refreshes: Vec<Instant>,
}

enum Trouble {
    /// The server does not send the file.
    Refused(Error),
    /// It stopped in the middle of it.
    Broken(Error),
    /// The bytes cannot be put away.
    Storage(Error),
}

impl Loader {
    /// Returns once the file is complete, with what is known about it. After a
    /// failure it waits for [`Download::revive`].
    pub async fn run(mut self) -> Media {
        let mut failures = 0;
        while let Some((range, purpose)) = self.download.wanted().await {
            let start = range.start;
            let (end, result) = self.transfer(range, purpose).await;
            if end - start >= STEADY {
                failures = 0;
            }
            let error = match result {
                Ok(()) => continue,
                Err(Trouble::Refused(error)) if error.kind == ErrorKind::Expired => {
                    match self.refresh().await {
                        Ok(()) => continue,
                        Err(error) => error,
                    }
                }
                Err(Trouble::Refused(error) | Trouble::Storage(error)) => error,
                Err(Trouble::Broken(error)) => {
                    failures += 1;
                    if failures <= RETRIES {
                        self.clock.sleep(RETRY).await;
                        continue;
                    }
                    error
                }
            };
            // There may still be something to play. The network may be back when
            // that is over.
            if self.download.is_waited_for() {
                self.download.fail(error);
                self.download.revived().await;
            } else {
                self.download.needed().await;
            }
            failures = 0;
        }
        self.media
    }

    /// Loads a part, or less of it when the reader goes elsewhere. Also tells
    /// how far it came.
    async fn transfer(&self, range: Range<u64>, purpose: Purpose) -> (u64, Result<(), Trouble>) {
        let download = &self.download;
        let (mut at, end) = (range.start, range.end);
        let answer = self.backend.audio(AudioRequest {
            media: self.media.clone(),
            range,
            duration: self.duration,
            purpose,
        });
        let Some(answer) = unless(download.strayed(at), answer).await else {
            return (at, Ok(()));
        };
        let mut stream = match answer {
            Ok(stream) => stream,
            Err(error) => return (at, Err(Trouble::Refused(error))),
        };
        while at < end {
            let Some(chunk) = unless(download.strayed(at), stream.next()).await else {
                break;
            };
            let bytes = match chunk {
                Some(Ok(bytes)) => bytes,
                Some(Err(error)) => return (at, Err(Trouble::Broken(error))),
                None => {
                    let error = Error::new(ErrorKind::Server, "the audio file ended early");
                    return (at, Err(Trouble::Broken(error)));
                }
            };
            let fitting = bytes.len().min((end - at) as usize);
            if let Err(error) = download.write(at, &bytes[..fitting]) {
                return (at, Err(Trouble::Storage(storage(&error))));
            }
            at += fitting as u64;
        }
        (at, Ok(()))
    }

    /// Gets a new address for the same file.
    async fn refresh(&mut self) -> Result<()> {
        let refused = |why: &str| Err(Error::new(ErrorKind::Expired, why));
        let now = self.clock.now();
        let before = self.refreshes.len().checked_sub(REFRESHES);
        let allowed = before.is_none_or(|at| now.duration_since(self.refreshes[at]) > REFRESH_SPAN);
        self.refreshes.push(now);
        if !allowed {
            return refused("the address stops working again and again");
        }
        let answer = self.backend.media(MediaRequest {
            scene: Scene::Elsewhere,
            ..self.question.request
        });
        let Some(media) = unless(self.clock.sleep(REFRESH_WAIT), answer).await else {
            return refused("no new address came in time");
        };
        let media = media?;
        if media.md5.is_none() || media.md5 != self.media.md5 {
            return refused("the new address is for another file");
        }
        self.media = media;
        self.recent.put(self.question, &self.media, now);
        Ok(())
    }
}

/// `None` if `stop` is ready before `work` is.
pub(crate) async fn unless<T>(
    stop: impl Future<Output = ()>,
    work: impl Future<Output = T>,
) -> Option<T> {
    let work = async { Some(work.await) };
    let stop = async {
        stop.await;
        None
    };
    future::or(work, stop).await
}

pub(crate) fn storage(error: &io::Error) -> Error {
    Error::new(ErrorKind::Storage, error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_reader_does_not_end_the_transfer_that_feeds_it() {
        let data = Data::memory(1 << 20).expect("it is small");
        let download = Download::new(1 << 20, data);
        let mut cx = Context::from_waker(Waker::noop());
        let mut buf = [0; 100];
        assert!(download.poll_read_at(&mut cx, 0, &mut buf).is_pending());

        // More than it waited for arrives before it looks again.
        download.write(0, &[1; 8192]).expect("in memory");
        assert!(!download.is_waited_for());
        assert!(future::block_on(future::poll_once(download.strayed(8192))).is_none());

        let read = download.poll_read_at(&mut cx, 0, &mut buf);
        assert!(matches!(read, Poll::Ready(Ok(100))));

        // Going far away does end it.
        assert!(
            download
                .poll_read_at(&mut cx, 8192 + 2 * SOON, &mut buf)
                .is_pending()
        );
        assert!(future::block_on(future::poll_once(download.strayed(8192))).is_some());
    }
}
