use std::{
    fs::{self, File, OpenOptions},
    io,
    os::windows::fs::FileExt,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError, RwLock},
};

use crate::cache::digest;

/// The most of a file that is held in memory.
const MOST_IN_MEMORY: u64 = 512 << 20;

/// Where the bytes of a file that is being loaded are put, in any order.
pub(crate) enum Data {
    File {
        file: File,
        /// To be removed in the end; `None` once the file is kept.
        path: Mutex<Option<PathBuf>>,
    },
    Memory(RwLock<Box<[u8]>>),
}

impl Data {
    /// Takes up all of the space at once, so that a full disk shows here and
    /// not in the middle of a song.
    pub fn create(path: PathBuf, size: u64) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)?;
        // Tells other processes that it is in use. At worst one removes it, and
        // it cannot be kept.
        let _ = file.try_lock();
        // From here on it is removed when something goes wrong.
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

    /// `bytes` have to fit into the size.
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

    /// Makes sure that the bytes are on the disk before the name says so.
    pub fn sync(&self) -> io::Result<()> {
        match self {
            Self::File { file, .. } => file.sync_all(),
            Self::Memory(_) => Ok(()),
        }
    }

    /// Gives the file its final name. It stays open.
    pub fn keep_as(&self, to: &Path) -> io::Result<()> {
        let Self::File { file, path } = self else {
            return Err(io::ErrorKind::Unsupported.into());
        };
        let mut path = path.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(from) = path.as_ref() {
            fs::rename(from, to)?;
            *path = None;
            // Whoever opens it now is to read it.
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
