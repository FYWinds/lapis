use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
    thread::{self, Thread},
};

use symphonia::core::io::MediaSource;

/// The bytes of one audio file, some of which may still be on their way.
///
/// There is one reader at a time. Where it reads is the only sign of what it
/// needs: after a jump it asks for an offset far from the last one, and goes on
/// from there. Dropping the source is the sign that nothing more is needed.
pub trait ByteSource: Send + Sync + 'static {
    /// Length of the whole file, known from the start.
    fn size(&self) -> u64;

    /// Copies what is there at `offset`, at least one byte and as much as fits.
    /// Zero bytes mean the end of the file.
    ///
    /// Pending when nothing is there yet; the waker is called once that
    /// changes, including for the worse. An error is final: whoever loads the
    /// file retries on its own before reporting one.
    fn poll_read_at(
        &self,
        cx: &mut Context<'_>,
        offset: u64,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>>;
}

/// A complete file on disk.
pub struct FileSource {
    file: File,
    size: u64,
}

impl FileSource {
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        let file = File::open(path)?;
        let size = file.metadata()?.len();
        Ok(Self { file, size })
    }
}

impl ByteSource for FileSource {
    fn size(&self) -> u64 {
        self.size
    }

    fn poll_read_at(
        &self,
        _: &mut Context<'_>,
        offset: u64,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        Poll::Ready(std::os::windows::fs::FileExt::seek_read(
            &self.file, buf, offset,
        ))
    }
}

/// Gets a thread out of waiting for bytes.
#[derive(Default)]
pub(crate) struct Interrupt(AtomicBool);

impl Interrupt {
    /// The thread has to be unparked afterwards.
    pub fn raise(&self) {
        self.0.store(true, Ordering::Release);
    }

    pub fn lower(&self) {
        self.0.store(false, Ordering::Release);
    }

    pub fn is_raised(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

struct Unpark(Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

/// Reads a source front to back for the decoders, blocking the thread that
/// made it.
#[derive(Clone)]
pub(crate) struct SourceReader {
    source: Arc<dyn ByteSource>,
    size: u64,
    position: u64,
    interrupt: Arc<Interrupt>,
    waker: Waker,
}

impl SourceReader {
    pub fn new(source: Arc<dyn ByteSource>, interrupt: Arc<Interrupt>) -> Self {
        Self {
            size: source.size(),
            source,
            position: 0,
            interrupt,
            waker: Arc::new(Unpark(thread::current())).into(),
        }
    }

    pub fn size(&self) -> u64 {
        self.size
    }
}

impl Read for SourceReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.position >= self.size {
            return Ok(0);
        }
        let mut cx = Context::from_waker(&self.waker);
        loop {
            // Not `ErrorKind::Interrupted`: readers above take that as "again".
            if self.interrupt.is_raised() {
                return Err(io::Error::other("no longer wanted"));
            }
            match self.source.poll_read_at(&mut cx, self.position, buf) {
                Poll::Ready(read) => {
                    let read = read?;
                    self.position += read as u64;
                    return Ok(read);
                }
                Poll::Pending => thread::park(),
            }
        }
    }
}

impl Seek for SourceReader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let to = match to {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::End(delta) => self.size.checked_add_signed(delta),
            SeekFrom::Current(delta) => self.position.checked_add_signed(delta),
        };
        self.position = to.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.position)
    }
}

impl MediaSource for SourceReader {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.size)
    }
}
