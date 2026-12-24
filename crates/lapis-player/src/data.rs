use std::{
    fs::{self, File, OpenOptions},
    io,
    os::windows::fs::FileExt,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError, RwLock},
};

use crate::cache::digest;

/// The largest file that is held in memory, in bytes.
const MOST_IN_MEMORY: u64 = 512 << 20;

/// Storage for a file that is being loaded. It can be written in any order.
pub(crate) enum Data {
    File {
        file: File,
        /// Deleted on drop. `None` once the file has been moved to the cache.
        path: Mutex<Option<PathBuf>>,
    },
    Memory(RwLock<Box<[u8]>>),
}

impl Data {
    /// Allocates the full size up front, so that a full disk causes an error
    /// here rather than in the middle of a song.
    pub fn create(path: PathBuf, size: u64) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)?;
        // Marks the file as in use for other processes. If this fails, another
        // process may delete it, and it cannot be cached.
        let _ = file.try_lock();
        // From here on, `Drop` deletes the file if something fails.
        let data = Self::File {
            file,
            path: Mutex::new(Some(path)),
        };
        if let Self::File { file, .. } = &data {
            file.set_len(size)?;
        }
        Ok(data)
    }

    pub fn memory(size: u64) -> io::Result<Self> {
        if size > MOST_IN_MEMORY {
            let error = "the audio file is too large to be held in memory";
            return Err(io::Error::new(io::ErrorKind::OutOfMemory, error));
        }
        Ok(Self::Memory(RwLock::new(vec![0; size as usize].into())))
    }

    pub fn is_file(&self) -> bool {
        matches!(self, Self::File { .. })
    }

    /// `at + bytes.len()` must not exceed the size.
    pub fn write_at(&self, mut at: u64, mut bytes: &[u8]) -> io::Result<()> {
        match self {
            Self::File { file, .. } => {
                while !bytes.is_empty() {
                    let written = file.seek_write(bytes, at)?;
                    if written == 0 {
                        return Err(io::ErrorKind::WriteZero.into());
                    }
                    at += written as u64;
                    bytes = &bytes[written..];
                }
            }
            Self::Memory(memory) => {
                let mut memory = memory.write().unwrap_or_else(PoisonError::into_inner);
                let at = at as usize;
                memory[at..at + bytes.len()].copy_from_slice(bytes);
            }
        }
        Ok(())
    }

    pub fn read_at(&self, at: u64, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::File { file, .. } => file.seek_read(buf, at),
            Self::Memory(memory) => {
                let memory = memory.read().unwrap_or_else(PoisonError::into_inner);
                let rest = memory.get(at as usize..).unwrap_or_default();
                let count = rest.len().min(buf.len());
                buf[..count].copy_from_slice(&rest[..count]);
                Ok(count)
            }
        }
    }

    pub fn digest(&self) -> io::Result<String> {
        digest(|at, buf| self.read_at(at, buf))
    }

    /// Flushes the data to disk, which must happen before the file gets its
    /// final name.
    pub fn sync(&self) -> io::Result<()> {
        match self {
            Self::File { file, .. } => file.sync_all(),
            Self::Memory(_) => Ok(()),
        }
    }

    /// Moves the file to its final path. It stays open.
    pub fn keep_as(&self, to: &Path) -> io::Result<()> {
        let Self::File { file, path } = self else {
            return Err(io::ErrorKind::Unsupported.into());
        };
        let mut path = path.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(from) = path.as_ref() {
            fs::rename(from, to)?;
            *path = None;
            // The lock would prevent others from reading the file.
            file.unlock()?;
        }
        Ok(())
    }
}

impl Drop for Data {
    fn drop(&mut self) {
        if let Self::File { path, .. } = self
            && let Some(path) = path.get_mut().unwrap_or_else(PoisonError::into_inner)
        {
            let _ = fs::remove_file(path);
        }
    }
}
