//! Everything behind the interface: the service, the player, the records and the
//! settings, the files on this machine, and what they have to do with each
//! other. Nothing in here knows about gpui.
//!
//! [`Ground`] comes before the first window, [`Engine::open`] while that is
//! drawn, and [`Engine::close`] after the last one is gone. In between the
//! interface calls what it needs, tells about changes of the account with
//! [`Engine::change`], and watches: the engine starts nothing by itself. Who
//! calls what, and when, is in `services`.
//!
//! What is marked as "not for the interface thread" waits for the disk or for
//! another thread. Everything else returns at once.

mod around;
pub mod instance;
mod local;
mod pictures;
mod queue;
mod session;
mod settings;
#[cfg(test)]
mod tests;

use std::{
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError, atomic::AtomicBool},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use async_channel::{Receiver, Sender};
use futures_lite::future::block_on;
use lapis_api::{Api, Upkeep};
use lapis_disk::{InstanceLock, Locked, Watch};
use lapis_files::{
    DOWNLOADS_SCHEMA, Downloads, DownloadsConfig, LIBRARY_SCHEMA, Library, LibraryOptions,
    UPLOADS_SCHEMA, Uploads, UploadsConfig,
};
use lapis_model::{
    Account, Answer, Backend, Error, ErrorKind, FileId, LyricSheet, Result, Song, UserId,
};
use lapis_player::{
    CacheConfig, Config, Heard, Listener, OnHeard, OutputError, Player, queue::Queue,
};
use lapis_store::{Database, Opened, Preferences, Profile, SCHEMA, Store};

#[cfg(feature = "devtools")]
use crate::fixtures;
#[cfg(any(test, feature = "devtools"))]
use crate::fixtures::FakeBackend;

pub use around::{Cached, Connection, is_proxy};
#[cfg(any(test, feature = "devtools"))]
pub use pictures::Fetch;
pub use pictures::Pictures;
pub use queue::EpisodeSpot;
pub use session::{Change, Changed};

use local::Files;
use queue::Restored;
use settings::Applied;

/// Where everything comes from.
#[derive(Clone)]
pub enum Source {
    Service,
    /// The service, for looking at real data: nothing is heard, and what is kept
    /// is kept in a directory of its own.
    #[cfg(feature = "devtools")]
    Quiet(PathBuf),
    /// Nothing is sent and nothing is heard, and what is kept is kept in a
    /// directory of its own. All else is as it always is.
    #[cfg(any(test, feature = "devtools"))]
    MadeUp {
        backend: Arc<FakeBackend>,
        dir: PathBuf,
    },
}

impl Source {
    /// Where the files are, and where downloads usually go.
    fn places(&self) -> io::Result<(PathBuf, PathBuf)> {
        let none = || io::Error::new(io::ErrorKind::NotFound, "this user has no folders");
        match self {
            Self::Service => {
                let music = dirs::audio_dir().or_else(dirs::home_dir);
                Ok((
                    dirs::data_local_dir().ok_or_else(none)?.join("lapis"),
                    music.ok_or_else(none)?.join("lapis"),
                ))
            }
            #[cfg(feature = "devtools")]
            Self::Quiet(dir) => Ok((dir.clone(), dir.join("downloads"))),
            #[cfg(any(test, feature = "devtools"))]
            Self::MadeUp { dir, .. } => Ok((dir.clone(), dir.join("downloads"))),
        }
    }
}

/// The data directory, for this process alone, and the settings in it.
pub struct Ground {
    preferences: Arc<Preferences>,
    dir: PathBuf,
    /// Where downloads go when nothing else was chosen.
    music: PathBuf,
    /// Free again when everything else is gone.
    _lock: InstanceLock,
}

pub enum Taken {
    Ours(Ground),
    /// Another process works with this directory. It must not be touched.
    Running(PathBuf),
}

impl Ground {
    /// Waits for the disk. The first window would have the wrong looks without
    /// the settings.
    pub fn take(source: &Source) -> io::Result<Taken> {
        let (dir, music) = source.places()?;
        Ok(match lapis_disk::lock(&dir)? {
            Locked::Running => Taken::Running(dir),
            Locked::Ours(lock) => Taken::Ours(Self {
                preferences: Arc::new(Preferences::open(&dir)),
                dir,
                music,
                _lock: lock,
            }),
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn preferences(&self) -> &Preferences {
        &self.preferences
    }

    /// Until the file can be read, the settings are not the ones of the user.
    /// Going by them could sign them out, or send something past their proxy.
    async fn settled(&self) {
        let mut watch = self.preferences.watch();
        while self.preferences.unread().is_some() && watch.changed().await {}
    }
}

/// Something the user has to be told that they did not ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// The file was damaged. What could not be understood is only in this one.
    SettingsReplaced(PathBuf),
    /// The same for the records.
    RecordsReplaced(PathBuf),
    /// The records cannot be used, so nothing is kept for the next time.
    RecordsUnusable,
    /// Nothing can be loaded: what is set up as a proxy is none.
    BadProxy,
}

pub struct Engine {
    // The order matters: they are dropped one after the other. The player hands
    // the last reports to the service and what was heard to the records; all of
    // them write to the database, which writes what is left when it goes.
    player: Player,
    /// Of who is signed in.
    uploads: Mutex<Option<Uploads>>,
    downloads: Arc<Downloads>,
    local: Arc<Library>,
    backend: Arc<dyn Backend>,
    /// What only the service itself has. Nobody else holds on to it.
    api: Option<Arc<Api>>,
    connection: Arc<dyn Connection>,
    pictures: Arc<Pictures>,
    account: Mutex<Option<Account>>,
    /// Of the account, or of nobody.
    profile: Arc<Mutex<Profile>>,
    /// The queue that was written down last. Held while the queue and the
    /// profile it is kept in change together.
    kept: Mutex<Option<Arc<Queue>>>,
    offline: AtomicBool,
    applied: Mutex<Applied>,
    /// Where the downloads are, which the music library leaves alone.
    excluded: Mutex<Vec<PathBuf>>,
    notices: Sender<Notice>,
    store: Store,
    ground: Arc<Ground>,
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Milliseconds since the epoch.
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_millis() as i64)
}

fn listener(account: &Account) -> Listener {
    Listener {
        user: account.user.id,
        membership: account.membership,
    }
}

/// What was downloaded is not the user's own music as well.
fn library_options(downloads: Vec<PathBuf>) -> LibraryOptions {
    LibraryOptions {
        excluded: downloads,
        ..LibraryOptions::default()
    }
}

/// Where downloads are, once their records are read.
async fn download_folders(downloads: &Downloads) -> Vec<PathBuf> {
    let mut watch = downloads.watch();
    while !downloads.state().loaded && watch.changed().await {}
    downloads.state().folders()
}

fn failed(error: impl std::fmt::Display) -> Error {
    Error::new(ErrorKind::Storage, error.to_string())
}

/// The player, on the devices of this computer or on none.
fn start_player(source: &Source, config: Config) -> std::result::Result<Player, OutputError> {
    match source {
        Source::Service => Player::new(config),
        #[cfg(feature = "devtools")]
        Source::Quiet(_) => Player::with_host(|| Ok(fixtures::Silence::default()), config),
        #[cfg(any(test, feature = "devtools"))]
        Source::MadeUp { backend, .. } => {
            let silence = backend.silence();
            Player::with_host(move || Ok(silence), config)
        }
    }
}

impl Engine {
    /// Starts everything, as whoever was signed in the last time. Then asks for
    /// [`Engine::change`] with what [`Accounts::refresh_account`] answers.
    /// Not for the interface thread.
    ///
    /// The notices are for the user, now and later.
    ///
    /// [`Accounts::refresh_account`]: lapis_model::Accounts::refresh_account
    pub async fn open(ground: Arc<Ground>, source: Source) -> Result<(Self, Receiver<Notice>)> {
        ground.settled().await;
        let settings = ground.preferences.get();
        let (notices, told) = async_channel::unbounded();
        let tell = |notice| {
            // Fails only when nobody is there to be told.
            let _ = notices.try_send(notice);
        };
        let backup = ground.preferences.backup();
        if let Some(backup) = &backup {
            tell(Notice::SettingsReplaced(backup.clone()));
        }

        let dir = &ground.dir;
        let schemas = [SCHEMA, LIBRARY_SCHEMA, DOWNLOADS_SCHEMA, UPLOADS_SCHEMA];
        let database = Database::open(dir.join("lapis.db"), schemas);
        match database.opened().await? {
            Opened::AsLeft => {}
            Opened::Replaced(old) => tell(Notice::RecordsReplaced(old)),
            Opened::InMemory(why) => {
                log::error!("the records cannot be used: {why}");
                tell(Notice::RecordsUnusable);
            }
        }
        let store = Store::new(database.clone(), dir);

        let kept_pictures = dir.join("pictures");
        let backend: Arc<dyn Backend>;
        let connection: Arc<dyn Connection>;
        let (api, pictures) = match &source {
            #[cfg(any(test, feature = "devtools"))]
            Source::MadeUp { backend: fake, .. } => {
                let pictures = Pictures::from(fake.pictures(), kept_pictures);
                backend = fake.clone();
                connection = fake.clone();
                drop(connection.set_signer(settings::signer(&settings.signing)));
                (None, pictures)
            }
            _ => {
                let api = Arc::new(
                    Api::new(lapis_api::Config {
                        random_device: settings.privacy.random_device,
                        proxy: settings::proxy(&settings.proxy).unwrap_or_else(|| {
                            tell(Notice::BadProxy);
                            settings::nowhere()
                        }),
                        data_dir: dir.clone(),
                        signer: settings::signer(&settings.signing),
                        upkeep: Upkeep::default(),
                    })
                    .map_err(failed)?,
                );
                let pictures = Pictures::new(kept_pictures, &settings.proxy).map_err(failed)?;
                backend = api.clone();
                connection = api.clone();
                (Some(api), pictures)
            }
        };
        let account = backend.account().await?;
        let profile = store.profile(account.as_ref().map(|account| account.user.id));
        if let Err(error) = backend.set_reporting(settings.privacy.report_plays).await {
            log::warn!("what is played goes unreported: {error}");
        }
        let restored = Restored::from(&profile).await;

        // Until there is a window, nobody knows on which screen.
        let display_scale = 1.0;
        let downloads = Arc::new(Downloads::open(DownloadsConfig {
            database: database.clone(),
            playback: backend.clone(),
            catalog: backend.clone(),
            cloud: backend.clone(),
            pictures: pictures.fetch(),
            settings: settings::downloads(&settings.downloads, &ground.music, display_scale),
        }));
        let excluded = download_folders(&downloads).await;
        let local = Arc::new(Library::open(
            database.clone(),
            ground.preferences.clone(),
            library_options(excluded.clone()),
        ));

        let profile = Arc::new(Mutex::new(profile));
        let config = Config {
            backend: backend.clone(),
            listener: account.as_ref().map(listener),
            cache: Some(CacheConfig {
                dir: dir.join("audio"),
                limit: settings::cache_limit(&settings.cache),
            }),
            files: Some(Arc::new(Files {
                library: local.clone(),
                downloads: downloads.clone(),
            })),
            on_heard: Some(note_plays(profile.clone())),
            queue: restored.queue,
            from: restored.at,
            settings: settings::player(&settings),
        };
        let player = start_player(&source, config)
            .map_err(|error| Error::new(ErrorKind::NoOutput, error.to_string()))?;

        let engine = Self {
            kept: Mutex::new(Some(player.snapshot().queue)),
            offline: AtomicBool::new(false),
            player,
            uploads: Mutex::new(None),
            downloads,
            local,
            backend,
            api,
            connection,
            pictures: Arc::new(pictures),
            profile,
            applied: Mutex::new(Applied {
                settings,
                backup,
                display_scale,
            }),
            excluded: Mutex::new(excluded),
            notices,
            store,
            ground,
            account: Mutex::new(None),
        };
        if let Some(account) = account {
            engine.open_uploads(account.user.id);
            *lock(&engine.account) = Some(account);
        }
        engine.hold_transfers();
        engine.recall_episodes().await;
        Ok((engine, told))
    }

    /// Ends everything in the right order, with all that is to be kept written
    /// down. Whoever else holds the engine keeps it from ending in time: then
    /// only what was heard last is lost. Not for the interface thread, unless
    /// there is no window any more.
    pub fn close(engine: Arc<Self>) {
        engine.keep_all();
        if let Err(error) = block_on(engine.store.database().flush()) {
            log::error!("the last records are lost: {error}");
        }
        if let Err(error) = block_on(engine.preferences().flush()) {
            log::error!("the last settings are lost: {error}");
        }
        // Something in the background may be using it at this moment.
        for _ in 0..100 {
            if Arc::strong_count(&engine) == 1 {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        log::error!("somebody still uses the engine");
    }

    /// Who is signed in.
    pub fn account(&self) -> Option<Account> {
        lock(&self.account).clone()
    }

    pub fn backend(&self) -> &Arc<dyn Backend> {
        &self.backend
    }

    /// To play a list, use [`Engine::play`].
    pub fn player(&self) -> &Player {
        &self.player
    }

    /// Where everything is kept.
    pub fn dir(&self) -> &Path {
        &self.ground.dir
    }

    pub fn preferences(&self) -> &Preferences {
        &self.ground.preferences
    }

    pub fn pictures(&self) -> &Arc<Pictures> {
        &self.pictures
    }

    pub fn downloads(&self) -> &Downloads {
        &self.downloads
    }

    /// Has the music library leave alone what the downloads are in now. To be
    /// called when those tell about a change. Goes through all of them.
    pub fn follow_downloads(&self) {
        let folders = self.downloads.state().folders();
        let mut excluded = lock(&self.excluded);
        if *excluded != folders {
            *excluded = folders.clone();
            self.local.set_options(library_options(folders));
        }
    }

    /// The uploads of who is signed in.
    pub fn uploads<T>(&self, use_them: impl FnOnce(&Uploads) -> T) -> Option<T> {
        lock(&self.uploads).as_ref().map(use_them)
    }

    /// Tells of changes to them, as long as nobody else signs in.
    pub fn watch_uploads(&self) -> Option<Watch> {
        self.uploads(Uploads::watch)
    }

    /// The music library of this machine.
    pub fn local(&self) -> &Library {
        &self.local
    }

    /// A song in the music library of this machine.
    pub fn local_song(&self, song: FileId) -> Option<Song> {
        self.local.state().songs.get(song).map(|local| local.song())
    }

    /// The cover of a song in the music library of this machine.
    pub fn local_cover(&self, song: FileId) -> Answer<Option<Vec<u8>>> {
        self.local.cover(song)
    }

    /// The lyrics that lie beside a song on this machine.
    pub fn local_lyrics(&self, song: FileId) -> Answer<Option<LyricSheet>> {
        self.local.lyrics(song)
    }

    /// The records of who is signed in now. Not to be kept: it stays with that
    /// account.
    pub fn profile(&self) -> Profile {
        lock(&self.profile).clone()
    }

    /// Tells of changes to the music library of this machine.
    pub fn watch_local(&self) -> Watch {
        self.local.watch()
    }

    pub fn watch_settings(&self) -> Watch {
        self.preferences().watch()
    }

    fn open_uploads(&self, account: UserId) {
        let at_once = lock(&self.applied).settings.downloads.at_once;
        let uploads = Uploads::open(UploadsConfig {
            database: self.store.database().clone(),
            cloud: self.backend.clone(),
            account,
            at_once: at_once.into(),
        });
        *lock(&self.uploads) = Some(uploads);
    }

    fn tell(&self, notice: Notice) {
        // Fails only when nobody is there to be told.
        let _ = self.notices.try_send(notice);
    }
}

/// The statistics on this machine. They have nothing to do with what the
/// service is told.
fn note_plays(profile: Arc<Mutex<Profile>>) -> OnHeard {
    Box::new(move |heard: Heard| {
        // It is written whether or not anybody waits.
        drop(lock(&profile).add_play(heard.track, heard.listened, heard.duration));
    })
}
