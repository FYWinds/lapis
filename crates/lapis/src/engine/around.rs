//! Engine functions that only the settings pages and the onboarding use: local
//! folders and caches, the proxy, and request signing.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use lapis_api::SigningStatus;
use lapis_disk::Watch;
use lapis_model::Answer;
use lapis_store::settings as stored;

use super::{Engine, lock, settings};

/// Whether these settings are valid: a complete proxy server, or a mode that
/// needs none.
pub fn is_proxy(proxy: &stored::Proxy) -> bool {
    settings::proxy(proxy).is_some()
}

/// Size of the caches on this machine, in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Cached {
    /// Played songs.
    pub songs: u64,
    /// Pictures and page contents.
    pub rest: u64,
}

impl Cached {
    pub fn all(self) -> u64 {
        self.songs + self.rest
    }
}

impl Engine {
    pub fn download_folder(&self) -> PathBuf {
        settings::download_folder(&self.preferences().get().downloads, &self.ground.music)
    }

    /// The default download folder.
    pub fn usual_download_folder(&self) -> &Path {
        &self.ground.music
    }

    /// Returns the size of the caches after trimming them to the limits in the
    /// settings, so that a new limit shows at once.
    pub fn cached(&self) -> impl Future<Output = Cached> + Send + use<> {
        let now = self.preferences().get();
        let limit = settings::cache_limit(now.cache.limit_gb);
        let songs = self.player.set_cache_limit(limit);
        let limit = settings::cache_limit(now.cache.pictures_gb);
        self.pictures.set_limit(limit);
        let (pages, pictures) = (self.store.cache_size(), self.pictures.kept());
        async move {
            Cached {
                songs: songs.await,
                rest: pages.await.unwrap_or(0) + pictures.await,
            }
        }
    }

    /// Clears the caches except for the current song. Returns what is left.
    pub fn clear_cached(&self) -> impl Future<Output = Cached> + Send + use<> {
        let songs = self.player.clear_cache();
        let (cleared, pictures) = (self.store.clear_cache(), self.pictures.clear());
        let pages = self.store.cache_size();
        async move {
            if let Err(error) = cleared.await {
                log::warn!("the page cache cannot be cleared: {error}");
            }
            Cached {
                songs: songs.await,
                rest: pages.await.unwrap_or(0) + pictures.await,
            }
        }
    }

    /// Clears the page cache, so that everything is requested again.
    #[cfg(feature = "devtools")]
    pub fn clear_pages(&self) {
        drop(self.store.clear_cache());
    }

    /// Tests whether the service can be reached through this proxy. `None` if
    /// the settings do not describe a valid proxy.
    pub fn try_proxy(&self, proxy: &stored::Proxy) -> Option<Answer<()>> {
        Some(self.connection.try_proxy(settings::proxy(proxy)?))
    }

    pub fn signing(&self) -> SigningStatus {
        self.connection.signing()
    }

    pub fn watch_signing(&self) -> Watch {
        self.connection.watch_signing()
    }

    /// Switches to another signer and returns the resulting status. Also updates
    /// the applied settings: otherwise [`Engine::follow_settings`] would connect
    /// a second time. Do not call on the UI thread.
    pub fn set_signing(&self, signing: stored::Signing) -> Answer<SigningStatus> {
        let mut applied = lock(&self.applied);
        Arc::make_mut(&mut applied.settings).signing = signing.clone();
        let signer = settings::signer(&signing);
        self.preferences()
            .update(|settings| settings.signing = signing);
        self.connection.set_signer(signer)
    }

    /// Tries to connect to the signer again and returns the resulting status.
    pub fn retry_signing(&self) -> Answer<SigningStatus> {
        self.connection.retry_signing()
    }
}
