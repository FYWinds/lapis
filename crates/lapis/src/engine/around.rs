//! What only the pages for the settings and the first start ask for: the folders
//! on this machine, how to reach the network, and who signs requests.

use std::path::{Path, PathBuf};

use lapis_api::{Api, Proxy, SignerConfig, SigningStatus};
use lapis_disk::Watch;
use lapis_files::Library;
use lapis_model::Answer;
use lapis_store::{Store, settings as stored};

use super::{Engine, settings};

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

impl Connection for Api {
    fn try_proxy(&self, proxy: Proxy) -> Answer<()> {
        Api::try_proxy(self, proxy)
    }

    fn set_random_device(&self, random: bool) -> Answer<()> {
        Api::set_random_device(self, random)
    }

    fn signing(&self) -> SigningStatus {
        Api::signing(self)
    }

    fn watch_signing(&self) -> Watch {
        Api::watch_signing(self)
    }

    fn retry_signing(&self) -> Answer<SigningStatus> {
        Api::retry_signing(self)
    }

    fn set_signer(&self, signer: SignerConfig) -> Answer<SigningStatus> {
        Api::set_signer(self, signer)
    }
}

/// Whether this names a server, or needs none.
pub fn is_proxy(proxy: &stored::Proxy) -> bool {
    settings::proxy(proxy).is_some()
}

impl Engine {
    /// The music library of this machine.
    pub fn local(&self) -> &Library {
        &self.local
    }

    /// The records of everybody who was signed in here.
    pub fn store(&self) -> &Store {
        &self.store
    }

    /// Where everything is kept.
    pub fn dir(&self) -> &Path {
        self.ground.dir()
    }

    /// Where downloads go.
    pub fn download_folder(&self) -> PathBuf {
        settings::download_folder(&self.preferences().get().downloads, &self.ground.music)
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

    /// Looks for who signs once more. Answers with what came of it.
    pub fn retry_signing(&self) -> Answer<SigningStatus> {
        self.connection.retry_signing()
    }
}
