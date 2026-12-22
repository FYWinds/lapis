use std::pin::Pin;

use crate::{
    Accounts, Catalog, Cloud, Discovery, Library, Playback, Podcasts, Result, Search, Social,
};

/// An answer on its way. It must make progress on any executor: a backend that
/// needs a runtime of its own hands the work over to it.
pub type Answer<T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'static>>;

/// Where everything comes from. The network layer is one, made-up data for
/// building the interface is another; the interface cannot tell them apart.
///
/// This is the sum of its parts, so whatever implements them all is one. Who
/// needs only a part asks for that: the player gets by with [`Playback`].
///
/// A method grows here only together with the page that needs it.
///
/// # Dropping an answer
///
/// gives up on what was asked. A change is not given up: once a method that
/// changes something was called it is carried out, whether or not anybody
/// waits for the answer.
///
/// # Changing something
///
/// The interface shows a change at once and asks for it afterwards. When that
/// fails, the thing is as it was before, and so should the interface be; the
/// error says why. Only after [`Offline`](crate::ErrorKind::Offline) and
/// [`Server`](crate::ErrorKind::Server) nobody knows whether it happened:
/// asking for the thing itself tells.
pub trait Backend:
    Accounts + Library + Catalog + Discovery + Search + Playback + Social + Podcasts + Cloud
{
}

impl<T> Backend for T where
    T: Accounts + Library + Catalog + Discovery + Search + Playback + Social + Podcasts + Cloud
{
}

// Everybody holds it as a trait object; a method that prevents that should fail
// here and not in the crates that use it.
const _: Option<&dyn Backend> = None;
