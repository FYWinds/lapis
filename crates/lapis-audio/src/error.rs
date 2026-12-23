use std::{borrow::Cow, io, sync::Arc};

use symphonia::core::errors::Error as Symphonia;

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Why a file cannot be played.
#[derive(Debug, Clone, thiserror::Error)]
pub enum Error {
    /// The file is valid, but there is no decoder for it.
    #[error("no decoder for {0}")]
    Unsupported(Unsupported),
    #[error("not an audio file of a known format")]
    Unrecognized,
    #[error("damaged audio file: {0}")]
    Damaged(Cow<'static, str>),
    /// The byte source reported an error.
    #[error("cannot read the audio file: {0}")]
    Source(Arc<io::Error>),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Unsupported {
    #[error("Dolby audio")]
    Dolby,
    #[error("Audio Vivid")]
    AudioVivid,
    /// The name of the format, as far as it is known.
    #[error("{0}")]
    Other(Cow<'static, str>),
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            Self::Damaged("the file ends too early".into())
        } else {
            Self::Source(Arc::new(error))
        }
    }
}

impl From<Symphonia> for Error {
    fn from(error: Symphonia) -> Self {
        match error {
            Symphonia::IoError(error) => error.into(),
            Symphonia::Unsupported(what) => Self::Unsupported(Unsupported::Other(what.into())),
            Symphonia::DecodeError(what) | Symphonia::LimitError(what) => {
                Self::Damaged(what.into())
            }
            other => Self::Damaged(other.to_string().into()),
        }
    }
}
