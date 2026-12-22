//! What is uploaded, a piece at a time.

use std::{fs::File, io, ops::Range, os::windows::fs::FileExt, path::Path};

use bytes::Bytes;
use lapis_model::{Error, ErrorKind, Result};
use md5::{Digest, Md5};
use tokio::task::{block_in_place, yield_now};

const DIGEST_PIECE: u64 = 1024 * 1024;

pub enum Content {
    Bytes(Bytes),
    /// With its size. Never in memory as a whole.
    File(File, u64),
}

impl Content {
    pub fn open(path: &Path) -> Result<Self> {
        block_in_place(|| {
            let file = File::open(path)?;
            let size = file.metadata()?.len();
            Ok(Self::File(file, size))
        })
        .map_err(|error| unreadable(&error))
    }

    pub fn size(&self) -> u64 {
        match self {
            Self::Bytes(bytes) => bytes.len() as u64,
            Self::File(_, size) => *size,
        }
    }

    /// `range` has to be within the size, and small.
    pub fn piece(&self, range: Range<u64>) -> Result<Bytes> {
        match self {
            Self::Bytes(bytes) => Ok(bytes.slice(range.start as usize..range.end as usize)),
            Self::File(file, _) => {
                let mut piece = vec![0; (range.end - range.start) as usize];
                block_in_place(|| read_at(file, &mut piece, range.start))
                    .map_err(|error| unreadable(&error))?;
                Ok(piece.into())
            }
        }
    }

    /// Lower-case hex. Can be given up between two pieces.
    pub async fn md5(&self) -> Result<String> {
        let mut digest = Md5::new();
        let mut start = 0;
        while start < self.size() {
            let end = self.size().min(start + DIGEST_PIECE);
            let piece = self.piece(start..end)?;
            block_in_place(|| digest.update(&piece));
            start = end;
            yield_now().await;
        }
        let digest = digest.finalize();
        Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
    }
}

/// Several pieces can be read at the same time: none of them depends on where
/// the file stands.
fn read_at(file: &File, mut piece: &mut [u8], mut at: u64) -> io::Result<()> {
    while !piece.is_empty() {
        match file.seek_read(piece, at) {
            // Somebody cut it short in the meantime.
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(length) => {
                piece = &mut piece[length..];
                at += length as u64;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn unreadable(error: &io::Error) -> Error {
    let detail = format!("upload: the file cannot be read: {}", error.kind());
    Error::new(ErrorKind::Storage, detail)
}
