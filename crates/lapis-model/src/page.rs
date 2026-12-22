use std::sync::Arc;

use serde::{Deserialize, Serialize};

/// A piece of a list that comes in pieces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    /// The length of the whole list, where the service tells.
    pub total: Option<u32>,
    /// Asks for the piece after this one; `None` at the end. A piece can be
    /// empty and still not be the last.
    pub next: Option<Cursor>,
}

/// A place in a list. Means something only to the backend it came from, and
/// only for the same question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Cursor(Arc<str>);

impl Cursor {
    pub fn new(place: impl Into<Arc<str>>) -> Self {
        Self(place.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}
