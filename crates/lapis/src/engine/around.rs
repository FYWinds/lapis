//! What only the pages for the settings and the first start ask for: the folders
//! on this machine, how to reach the network, and who signs requests.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use lapis_api::{Api, Proxy, SignerConfig, SigningStatus};
use lapis_disk::Watch;
use lapis_model::Answer;
use lapis_store::settings as stored;

use super::{Engine, lock, settings};

/// What the service has beside its content.
pub trait Connection: Send + Sync {
    fn try_proxy(&self, proxy: Proxy) -> Answer<()>;
    /// Signs out as well. Changes nothing if it fails.
    fn set_random_device(&self, random: bool) -> Answer<()>;
    fn signing(&self) -> SigningStatus;
    fn watch_signing(&self) -> Watch;
    fn retry_signing(&self) -> Answer<SigningStatus>;
    fn set_signer(&self, signer: SignerConfig) -> Answer<SigningStatus>;
}

macro_rules! connection {
    ($service:ty) => {
        impl Connection for $service {
            fn try_proxy(&self, proxy: Proxy) -> Answer<()> {
                Self::try_proxy(self, proxy)
            }

            fn set_random_device(&self, random: bool) -> Answer<()> {
                Self::set_random_device(self, random)
            }

            fn signing(&self) -> SigningStatus {
                Self::signing(self)
            }

            fn watch_signing(&self) -> Watch {
                Self::watch_signing(self)
            }

            fn retry_signing(&self) -> Answer<SigningStatus> {
                Self::retry_signing(self)
            }

            fn set_signer(&self, signer: SignerConfig) -> Answer<SigningStatus> {
                Self::set_signer(self, signer)
            }
        }
    };
}

connection!(Api);
#[cfg(any(test, feature = "devtools"))]
connection!(lapis_fixtures::FakeBackend);

/// Whether this names a server, or needs none.
pub fn is_proxy(proxy: &stored::Proxy) -> bool {
    settings::proxy(proxy).is_some()
}

/// What is kept on this machine only to be there faster, in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Cached {
    /// Songs that were played.
    pub songs: u64,
    /// Pictures, and what pages showed.
    pub rest: u64,
}

impl Cached {
    pub fn all(self) -> u64 {
        self.songs + self.rest
    }
}

impl Engine {
    /// Where downloads go.
    pub fn download_folder(&self) -> PathBuf {
        settings::download_folder(&self.preferences().get().downloads, &self.ground.music)
    }

    /// Where they go when nothing else was chosen.
    pub fn usual_download_folder(&self) -> &Path {
        &self.ground.music
    }

    /// How much is kept. The songs are brought within the limit of the settings
    /// first, so that a new one shows at once.
    pub fn cached(&self) -> impl Future<Output = Cached> + Send + use<> {
        let limit = settings::cache_limit(&self.preferences().get().cache);
        let songs = self.player.set_cache_limit(limit);
        let (pages, pictures) = (self.store.cache_size(), self.pictures.kept());
        async move {
            Cached {
                songs: songs.await,
                rest: pages.await.unwrap_or(0) + pictures.await,
            }
        }
    }

    /// Removes all of it but the song that plays. Gives what is left.
    pub fn clear_cached(&self) -> impl Future<Output = Cached> + Send + use<> {
        let songs = self.player.clear_cache();
        let (cleared, pictures) = (self.store.clear_cache(), self.pictures.clear());
        let pages = self.store.cache_size();
        async move {
            if let Err(error) = cleared.await {
                log::warn!("what the pages showed stays in the cache: {error}");
            }
            Cached {
                songs: songs.await,
                rest: pages.await.unwrap_or(0) + pictures.await,
            }
        }
    }

    /// Whether the service can be reached this way. `None` if this is no proxy
    /// at all.
    pub fn try_proxy(&self, proxy: &stored::Proxy) -> Option<Answer<()>> {
        Some(self.connection.try_proxy(settings::proxy(proxy)?))
    }

    pub fn signing(&self) -> SigningStatus {
        self.connection.signing()
    }

    pub fn watch_signing(&self) -> Watch {
        self.connection.watch_signing()
    }

    /// Has somebody else sign from now on, and answers with what came of it.
    /// The settings are changed with it: whoever follows them would connect a
    /// second time otherwise. Not for the interface thread.
    pub fn set_signing(&self, signing: stored::Signing) -> Answer<SigningStatus> {
        let mut applied = lock(&self.applied);
        Arc::make_mut(&mut applied.settings).signing = signing.clone();
        let signer = settings::signer(&signing);
        self.preferences()
            .update(|settings| settings.signing = signing);
        self.connection.set_signer(signer)
    }

    /// Looks for who signs once more. Answers with what came of it.
    pub fn retry_signing(&self) -> Answer<SigningStatus> {
        self.connection.retry_signing()
    }
}
