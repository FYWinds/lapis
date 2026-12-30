//! Everything behind the interface: the service, the player, the database, the
//! settings, the files on this machine, and how they work together. Nothing in
//! here depends on gpui.
//!
//! [`Ground`] is created before the first window, [`Engine::open`] runs while
//! that window is drawn, and [`Engine::close`] runs after the last one is
//! closed. In between, the interface calls what it needs, reports account
//! changes with [`Engine::change`], and watches for updates: the engine starts
//! nothing by itself. `services` defines who calls what, and when.
//!
//! Functions marked "do not call on the UI thread" block on the disk or on
//! another thread. All others return at once.

mod around;
pub mod changes;
pub mod instance;
mod local;
mod network;
mod pictures;
mod queue;
pub mod releases;
mod session;
mod settings;
pub mod setup;
#[cfg(test)]
mod tests;

use std::{
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc},
    thread,
    time::Duration,
};

use async_channel::{Receiver, Sender};
use futures_lite::future::block_on;
use lapis_api::{Api, Connection, Upkeep};
use lapis_disk::{InstanceLock, Locked, Watch};
use lapis_files::{
    Added, DOWNLOADS_SCHEMA, Downloaded, Downloads, DownloadsConfig, DownloadsState, Item,
    LIBRARY_SCHEMA, LOUDNESS_SCHEMA, Library, LibraryOptions, Loaded, Loose, Meter, OfficialFolder,
    Songs, UPLOADS_SCHEMA, Upgrade, Uploads, UploadsConfig, official_folder,
};
use lapis_model::{
    Account, Answer, Backend, Error, ErrorKind, FileId, Quality, Result, Song, Track, UserId,
};
use lapis_player::{
    Better, CacheConfig, Config, Heard, Listener, OnHeard, OutputError, Player, Replaced,
    queue::Queue,
};
use lapis_store::{
    Database, Opened, Preferences, Profile, SCHEMA, Schema, Store, settings::Equalizer,
};

#[cfg(any(test, feature = "devtools"))]
use lapis_fixtures::FakeBackend;

pub use around::{Cached, is_proxy};
pub use local::OwnFile;
pub use network::Reach;
pub use pictures::{Pictures, public_address};
pub use queue::EpisodeSpot;
pub use session::{Change, Changed};

use local::Files;
use network::Line;
use settings::Applied;

/// The tables in the database file.
const SCHEMAS: [Schema; 5] = [
    SCHEMA,
    LIBRARY_SCHEMA,
    DOWNLOADS_SCHEMA,
    UPLOADS_SCHEMA,
    LOUDNESS_SCHEMA,
];

/// Where the data comes from.
#[derive(Clone)]
pub enum Source {
    Service,
    /// The service, for looking at real data: without sound, and with a separate
    /// data directory.
    #[cfg(feature = "devtools")]
    Quiet(PathBuf),
    /// Sends nothing, plays no sound, and uses a separate data directory.
    /// Everything else works as usual.
    #[cfg(any(test, feature = "devtools"))]
    MadeUp {
        backend: Arc<FakeBackend>,
        dir: PathBuf,
    },
}

impl Source {
    /// Returns the data directory and the default download folder.
    fn places(&self) -> io::Result<(PathBuf, PathBuf)> {
        let none = || io::Error::new(io::ErrorKind::NotFound, "user folders not found");
        match self {
            Self::Service => {
                if let Some(data) = setup::Home::here().and_then(setup::Home::data) {
                    let music = data.join("downloads");
                    return Ok((data, music));
                }
                let music = dirs::audio_dir().or_else(dirs::home_dir);
                Ok((
                    // Never the install directory, which is deleted when lapis
                    // is uninstalled. See `packaging/pack.ps1`.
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

/// The data directory, locked for this process, and the settings in it.
pub struct Ground {
    preferences: Arc<Preferences>,
    dir: PathBuf,
    /// The default download folder.
    music: PathBuf,
    /// Released after everything else is dropped.
    _lock: InstanceLock,
}

pub enum Taken {
    Ours(Ground),
    /// Another process is using this directory. It must not be touched.
    Running(PathBuf),
}

impl Ground {
    /// Blocks on the disk, because the first window needs the settings for its
    /// appearance.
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

    /// Waits until the settings file can be read. The defaults used until then
    /// could sign the user out, or send requests past their proxy.
    async fn settled(&self) {
        let mut watch = self.preferences.watch();
        while self.preferences.unread().is_some() && watch.changed().await {}
    }
}

/// Something to tell the user that is not a response to their action.
#[derive(Debug, Clone, PartialEq)]
pub enum Notice {
    /// The file was damaged. This backup is the only copy of what could not be
    /// parsed.
    SettingsReplaced(PathBuf),
    /// The same for the database.
    RecordsReplaced(PathBuf),
    /// The database cannot be used, so nothing is saved for the next start.
    RecordsUnusable,
    /// Nothing can be loaded because the configured proxy is invalid.
    BadProxy,
    /// Another output device is used, and its sound differs from that of the
    /// previous one.
    OutputChanged {
        device: Arc<str>,
        /// In percent. `None` if it is the same as before.
        volume: Option<u8>,
        /// Likewise.
        equalizer: Option<Equalizer>,
    },
}

/// All known files: the user's own and the downloaded ones.
type Metered = (Arc<Songs>, Arc<[Arc<Downloaded>]>);

pub struct Engine {
    // The order matters, because fields are dropped in this order. The player
    // hands its last reports to the service and the last plays to the database.
    // All of them write to the database, which flushes when it is dropped.
    player: Player,
    /// Uploads of the signed-in account.
    uploads: Mutex<Option<Uploads>>,
    downloads: Arc<Downloads>,
    local: Arc<Library>,
    meter: Arc<Meter>,
    /// The files last passed to `meter`.
    metered: Mutex<Option<Metered>>,
    backend: Arc<dyn Backend>,
    connection: Arc<dyn Connection>,
    pictures: Arc<Pictures>,
    account: Mutex<Option<Account>>,
    /// The profile of the account, or the one used while signed out.
    profile: Arc<Mutex<Profile>>,
    /// The queue that was saved last. The lock is held while the queue and the
    /// profile it is saved in change together.
    kept: Mutex<Option<Arc<Queue>>>,
    /// Queues that were replaced by another one. Saved while `kept` is locked, so
    /// that none is missed at shutdown.
    replaced: Receiver<Replaced>,
    /// The two ends of [`Self::replaced_queues`].
    past_queue: Sender<Replaced>,
    replaced_queues: Receiver<Replaced>,
    line: Arc<Line>,
    applied: Arc<Mutex<Applied>>,
    files: Arc<Files>,
    /// The options last passed to `local`.
    library_options: Mutex<LibraryOptions>,
    /// Songs that were fully loaded in a better quality than their files have.
    better: Receiver<Better>,
    /// Finds the download folder of the official client.
    official: Official,
    notices: Sender<Notice>,
    store: Store,
    ground: Arc<Ground>,
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

fn listener(account: &Account) -> Listener {
    Listener {
        user: account.user.id,
        membership: account.membership,
    }
}

/// Excludes the downloaded files from the music library. Other files in the
/// download folder still belong to it.
fn library_options(downloads: &DownloadsState) -> LibraryOptions {
    let folder = &downloads.folder;
    LibraryOptions {
        excluded: vec![folder.clone()],
        taken: downloads.paths_elsewhere(),
        loose: downloads.others.clone().map(|files| Loose {
            folder: folder.clone(),
            files,
        }),
        ..LibraryOptions::default()
    }
}

/// Returns the state of the downloads once it has been read from the database.
async fn loaded(downloads: &Downloads) -> Arc<DownloadsState> {
    let mut watch = downloads.watch();
    while !downloads.state().loaded && watch.changed().await {}
    downloads.state()
}

#[derive(Clone)]
enum Official {
    OfThisMachine,
    /// A folder that stands in for the one of the client, if it exists.
    #[cfg(any(test, feature = "devtools"))]
    MadeUp(PathBuf),
}

impl From<&Source> for Official {
    fn from(source: &Source) -> Self {
        match source {
            #[cfg(any(test, feature = "devtools"))]
            Source::MadeUp { dir, .. } => Self::MadeUp(dir.join("official")),
            _ => Self::OfThisMachine,
        }
    }
}

impl Official {
    async fn find(self) -> Option<OfficialFolder> {
        match self {
            Self::OfThisMachine => official_folder().await,
            #[cfg(any(test, feature = "devtools"))]
            Self::MadeUp(path) => {
                let files = path.read_dir().ok()?.flatten();
                let is_song = |file: &std::fs::DirEntry| {
                    let path = file.path();
                    path.is_file() && path.extension().is_some_and(|it| it != "lrc")
                };
                let songs = files.filter(is_song).count();
                (songs > 0).then_some(OfficialFolder { path, songs })
            }
        }
    }
}

fn failed(error: impl std::fmt::Display) -> Error {
    Error::new(ErrorKind::Storage, error.to_string())
}

/// Starts the player with the audio devices of this computer, or without sound.
fn start_player(source: &Source, config: Config) -> std::result::Result<Player, OutputError> {
    match source {
        Source::Service => Player::new(config),
        #[cfg(feature = "devtools")]
        Source::Quiet(_) => Player::with_host(|| Ok(lapis_fixtures::Silence::default()), config),
        #[cfg(any(test, feature = "devtools"))]
        Source::MadeUp { backend, .. } => {
            let silence = backend.silence();
            #[cfg(test)]
            return Player::with_test_time(silence.test_time(), move || Ok(silence), config);
            #[cfg(not(test))]
            Player::with_host(move || Ok(silence), config)
        }
    }
}

impl Engine {
    /// Starts the engine with the account from the last run. The caller must
    /// then pass the result of [`Accounts::refresh_account`] to
    /// [`Engine::change`]. Do not call on the UI thread.
    ///
    /// The receiver yields notices for the user as long as the engine runs.
    ///
    /// [`Accounts::refresh_account`]: lapis_model::Accounts::refresh_account
    pub async fn open(ground: Arc<Ground>, source: Source) -> Result<(Self, Receiver<Notice>)> {
        ground.settled().await;
        let settings = ground.preferences.get();
        let (notices, told) = async_channel::unbounded();
        let tell = |notice| {
            // Fails only when the receiver is gone.
            let _ = notices.try_send(notice);
        };
        let backup = ground.preferences.backup();
        if let Some(backup) = &backup {
            tell(Notice::SettingsReplaced(backup.clone()));
        }

        let dir = &ground.dir;
        let database = Database::open(dir.join("lapis.db"), SCHEMAS);
        match database.opened().await? {
            Opened::AsLeft => {}
            Opened::Replaced(old) => tell(Notice::RecordsReplaced(old)),
            Opened::InMemory(why) => {
                log::error!("the database cannot be used: {why}");
                tell(Notice::RecordsUnusable);
            }
        }
        let store = Store::new(database.clone(), dir);

        let kept_pictures = dir.join("pictures");
        let pictures_limit = settings::cache_limit(settings.cache.pictures_gb);
        let backend: Arc<dyn Backend>;
        let connection: Arc<dyn Connection>;
        let pictures = match &source {
            #[cfg(any(test, feature = "devtools"))]
            Source::MadeUp { backend: fake, .. } => {
                let pictures = Pictures::from(fake.pictures(), kept_pictures, pictures_limit);
                backend = fake.clone();
                connection = fake.clone();
                drop(connection.set_signer(settings::signer(&settings.signing)));
                pictures
            }
            _ => {
                let api = Arc::new(
                    Api::new(lapis_api::Config {
                        random_device: settings.privacy.random_device,
                        proxy: settings::proxy(&settings.proxy).unwrap_or_else(|| {
                            tell(Notice::BadProxy);
                            settings::nowhere()
                        }),
                        ways: settings::ways(&settings.service),
                        data_dir: dir.clone(),
                        signer: settings::signer(&settings.signing),
                        upkeep: Upkeep::default(),
                    })
                    .map_err(failed)?,
                );
                backend = api.clone();
                connection = api;
                Pictures::new(kept_pictures, pictures_limit, &settings.proxy).map_err(failed)?
            }
        };
        pictures.set_small(settings.service.small_pictures);
        let account = backend.account().await?;
        let profile = store.profile(account.as_ref().map(|account| account.user.id));
        if let Err(error) = backend.set_reporting(settings.privacy.report_plays).await {
            log::warn!("play reporting cannot be set up: {error}");
        }
        let queue = queue::restore(&profile).await;

        // The screen is unknown until there is a window.
        let display_scale = 1.0;
        let meter = Arc::new(Meter::open(database.clone()));
        let downloads = Arc::new(Downloads::open(DownloadsConfig {
            database: database.clone(),
            sound: backend.clone(),
            catalog: backend.clone(),
            cloud: backend.clone(),
            pictures: pictures.fetch(),
            meter: meter.clone(),
            settings: settings::downloads(&settings.downloads, &ground.music, display_scale),
        }));
        let library_options = library_options(&*loaded(&downloads).await);
        let local = Arc::new(Library::open(
            database.clone(),
            ground.preferences.clone(),
            library_options.clone(),
        ));
        let files = Arc::new(Files {
            library: local.clone(),
            downloads: downloads.clone(),
            meter: meter.clone(),
        });
        let (better, has_better) = async_channel::unbounded();
        let applied = Arc::new(Mutex::new(Applied {
            settings: settings.clone(),
            output_changed: false,
            backup,
            display_scale,
        }));
        let (replaces, replaced) = async_channel::unbounded();
        let (past_queue, replaced_queues) = async_channel::unbounded();

        let profile = Arc::new(Mutex::new(profile));
        let config = Config {
            backend: backend.clone(),
            listener: account.as_ref().map(listener),
            cache: Some(CacheConfig {
                dir: dir.join("audio"),
                limit: settings::cache_limit(settings.cache.limit_gb),
            }),
            files: Some(files.clone()),
            on_better: Some(Box::new(move |song| {
                // Fails only while the engine is shutting down.
                let _ = better.try_send(song);
            })),
            on_heard: Some(note_plays(profile.clone())),
            on_device: Some(settings::follow_output(
                ground.preferences.clone(),
                applied.clone(),
                notices.clone(),
            )),
            on_replaced: Some(Box::new(move |queue| {
                // Fails only while the engine is shutting down.
                let _ = replaces.try_send(queue);
            })),
            queue,
            settings: settings::player(&settings),
        };
        let player = start_player(&source, config)
            .map_err(|error| Error::new(ErrorKind::NoOutput, error.to_string()))?;

        let engine = Self {
            kept: Mutex::new(Some(player.snapshot().queue)),
            replaced,
            past_queue,
            replaced_queues,
            line: Arc::default(),
            player,
            uploads: Mutex::new(None),
            downloads,
            local,
            meter,
            metered: Mutex::default(),
            backend,
            connection,
            pictures: Arc::new(pictures),
            profile,
            applied,
            files,
            library_options: Mutex::new(library_options),
            better: has_better,
            official: Official::from(&source),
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
        engine.recall_heard().await;
        Ok((engine, told))
    }

    /// Saves everything, and stops playback so that the current track is added to
    /// the listening history. Stops waiting after `limit`. Use this if the process
    /// ends before [`Self::close`] can run.
    pub fn save_within(engine: Arc<Self>, limit: Duration) {
        let (done, is_done) = mpsc::channel();
        thread::spawn(move || {
            engine.keep_all();
            engine.player.close();
            engine.flush();
            // Fails if the limit has passed.
            let _ = done.send(());
        });
        if is_done.recv_timeout(limit).is_err() {
            log::error!("the last changes may be lost: saving takes too long");
        }
    }

    fn flush(&self) {
        // Both are written at the same time.
        let records = self.store.database().flush();
        let settings = self.preferences().flush();
        if let Err(error) = block_on(records) {
            log::error!("the last database changes are lost: {error}");
        }
        if let Err(error) = block_on(settings) {
            log::error!("the last settings changes are lost: {error}");
        }
    }

    /// Saves everything and shuts the engine down in the right order. If another
    /// reference keeps it alive for too long, only the latest plays are lost. Do
    /// not call on the UI thread while there is still a window.
    pub fn close(engine: Arc<Self>) {
        engine.keep_all();
        engine.flush();
        // A background task may still be using it.
        for _ in 0..100 {
            if Arc::strong_count(&engine) == 1 {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        log::error!("the engine is still in use");
    }

    /// Resolves when the engine is gone and its database is closed.
    #[cfg(all(test, feature = "devtools"))]
    pub fn closed(&self) -> impl Future<Output = ()> + use<> {
        self.store.closed()
    }

    /// The signed-in account.
    pub fn account(&self) -> Option<Account> {
        lock(&self.account).clone()
    }

    /// For background work. Use [`Self::ask`] for requests from the interface.
    pub fn backend(&self) -> &Arc<dyn Backend> {
        &self.backend
    }

    /// To play a list, use [`Engine::play`].
    pub fn player(&self) -> &Player {
        &self.player
    }

    /// The data directory.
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

    /// Tells the player about the downloads and excludes them from the music
    /// library. Call when the downloads change. Goes through all of them.
    pub fn follow_downloads(&self) {
        self.follow_files();
        let options = library_options(&self.downloads.state());
        let mut last = lock(&self.library_options);
        if *last != options {
            *last = options.clone();
            self.local.set_options(options);
        }
    }

    /// Tells the player which songs have local files. Call when the music
    /// library changes.
    pub fn follow_files(&self) {
        self.player.files_changed();
    }

    /// The local file that is played for a song or an episode from the service.
    /// Cheap enough to call for every row of a long list.
    pub fn file_of(&self, track: Track) -> Option<OwnFile> {
        self.files.of(track)
    }

    /// Downloads the items that are not in the music library yet.
    pub fn download(&self, items: Vec<Item>, quality: Quality) -> Answer<Added> {
        let is_there = |item: &Item| {
            let file = self.file_of(item.track());
            matches!(file, Some(OwnFile::Library(_)))
        };
        let (there, items): (Vec<_>, Vec<_>) = items.into_iter().partition(is_there);
        let answer = self.downloads.add(items, quality);
        Box::pin(async move {
            let mut added = answer.await?;
            added.already += there.len();
            Ok(added)
        })
    }

    /// The download folder of the official client; `None` if it cannot be
    /// found.
    pub fn official_folder(&self) -> impl Future<Output = Option<OfficialFolder>> + use<> {
        self.official.clone().find()
    }

    /// Songs that are playing in a better quality than their files have. Pass
    /// them to [`Self::keep_better`].
    pub fn better(&self) -> Receiver<Better> {
        self.better.clone()
    }

    /// Replaces the file of a song with the better version loaded for playback,
    /// if the user wants that and the service allows it. `song` is the current
    /// data from the service.
    pub fn keep_better(&self, better: Better, song: Song) {
        let is_wanted = self.preferences().get().downloads.upgrade_played;
        let is_given = song.access.keeps.is_some_and(|keeps| keeps > better.file);
        if !is_wanted || !is_given {
            return;
        }
        let quality = better.quality;
        let upgrade = Upgrade {
            item: Item::Song(song),
            from: better.file,
        };
        let loaded = better.md5.clone().map(|md5| Loaded {
            size: better.size,
            md5,
            read: Box::new(move |at, buffer| better.read_at(at, buffer)),
        });
        self.downloads.upgrade_quietly(upgrade, quality, loaded);
    }

    /// Gives access to the uploads of the signed-in account.
    pub fn uploads<T>(&self, use_them: impl FnOnce(&Uploads) -> T) -> Option<T> {
        lock(&self.uploads).as_ref().map(use_them)
    }

    /// Watches the uploads until another account signs in.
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

    /// The profile of the signed-in account. Do not store it: it stays bound to
    /// that account.
    pub fn profile(&self) -> Profile {
        lock(&self.profile).clone()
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
        // Fails only when the receiver is gone.
        let _ = self.notices.try_send(notice);
    }
}

/// Records plays for the local statistics, which are independent of the reports
/// to the service.
fn note_plays(profile: Arc<Mutex<Profile>>) -> OnHeard {
    Box::new(move |heard: Heard| {
        // It is saved whether or not the result is awaited.
        drop(lock(&profile).add_play(heard.track, heard.listened, heard.duration));
    })
}
