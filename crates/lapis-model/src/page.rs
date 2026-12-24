use std::sync::Arc;

use serde::{Deserialize, Serialize};

/// One page of a paginated list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    /// The length of the whole list, if the service provides it.
    pub total: Option<u32>,
    /// The cursor for the next page; `None` on the last one. A page can be empty
    /// without being the last.
    pub next: Option<Cursor>,
}

/// A position in a list. Only valid for the backend and the request it was
/// returned by.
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
