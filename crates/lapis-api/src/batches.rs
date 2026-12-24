//! Lookups of more items than fit into one request.

use std::{
    collections::{HashMap, HashSet},
    hash::Hash,
};

use futures_util::stream::{self, StreamExt, TryStreamExt};
use lapis_model::Result;

use crate::records::json::some_of;

/// Returns the IDs without duplicates.
pub fn distinct<Id: Copy + Eq + Hash>(ids: &[Id]) -> Vec<Id> {
    let mut seen = HashSet::with_capacity(ids.len());
    ids.iter().copied().filter(|id| seen.insert(*id)).collect()
}

/// Runs the requests, `at_once` of them concurrently, and returns the items in
/// the order of `ids`, without those that were not found. Each request returns
/// its items and the number of items that could not be read. A batch in which
/// nothing can be read does not affect the others.
///
/// The requests are created up front: with a closure in the stream that borrows
/// its input, the compiler cannot tell that the future is `Send`.
pub async fn collect<Id: Copy + Eq + Hash, T: Clone>(
    ids: &[Id],
    requests: Vec<impl Future<Output = Result<(Vec<T>, usize)>>>,
    at_once: usize,
    label: &str,
    id_of: impl Fn(&T) -> Id,
) -> Result<Vec<T>> {
    let found: Vec<(Vec<T>, usize)> = stream::iter(requests)
        .buffered(at_once)
        .try_collect()
        .await?;
    let skipped = found.iter().map(|(_, skipped)| skipped).sum();
    let found = found.into_iter().flat_map(|(things, _)| things).collect();
    let found: HashMap<Id, T> = some_of(found, skipped, label)?
        .into_iter()
        .map(|thing| (id_of(&thing), thing))
        .collect();
    Ok(ids.iter().filter_map(|id| found.get(id).cloned()).collect())
}
