//! Stands in for what is not written yet. Every use is one thing to do; this
//! file goes with the last one.

use lapis_model::{Answer, Error, ErrorKind};

/// Always fails, and says which method it was.
pub fn unfinished<T: Send + 'static>(method: &'static str) -> Answer<T> {
    Box::pin(std::future::ready(Err(not_yet(method))))
}

pub fn not_yet(method: &str) -> Error {
    let detail = format!("lapis-api: `{method}` is not implemented yet");
    Error::new(ErrorKind::Refused, detail)
}
