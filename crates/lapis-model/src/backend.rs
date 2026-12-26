use std::pin::Pin;

use crate::{
    Accounts, Catalog, Cloud, Discovery, Library, Messages, Playback, Podcasts, Result, Search,
    Social,
};

/// The future returned by backend methods. It must make progress on any
/// executor: a backend that needs its own runtime has to spawn the work there.
pub type Answer<T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'static>>;

/// The data source of the application. It is implemented by the network layer
/// and by a mock with made-up data for UI development; the interface cannot
/// tell them apart.
///
/// Implemented automatically for every type that implements all of its
/// supertraits. Code that needs only part of it should depend on that trait:
/// the player only needs [`Playback`].
///
/// Add a method here only together with the page that uses it.
///
/// # Cancellation
///
/// Dropping an [`Answer`] cancels a read. Methods that change something are not
/// canceled: once called, they run to completion whether or not the answer is
/// awaited.
///
/// # Optimiztic updates
///
/// The interface applies a change immediately and sends the request afterwards.
/// If the request fails, nothing was changed and the interface should revert;
/// the error says why. The exceptions are
/// [`Offline`](crate::ErrorKind::Offline) and
/// [`Server`](crate::ErrorKind::Server), where the change may or may not have
/// been applied: reload the item to find out.
pub trait Backend:
    Accounts + Library + Catalog + Discovery + Search + Playback + Social + Messages + Podcasts + Cloud
{
}

impl<T> Backend for T where
    T: Accounts
        + Library
        + Catalog
        + Discovery
        + Search
        + Playback
        + Social
        + Messages
        + Podcasts
        + Cloud
{
}

// Ensures that `Backend` stays dyn-compatible. It is used as a trait object
// everywhere, so a violation should fail here rather than in a dependent crate.
const _: Option<&dyn Backend> = None;
