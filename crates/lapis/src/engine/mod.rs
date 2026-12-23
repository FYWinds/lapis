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
    sync::{Arc, Mutex, MutexGuard, PoisonError},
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
    Better, CacheConfig, Config, Heard, Listener, OnHeard, OutputError, Player, queue::Queue,
};
use lapis_store::{Database, Opened, Preferences, Profile, SCHEMA, Schema, Store};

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

/// What is kept in the file with the records.
const SCHEMAS: [Schema; 5] = [
    SCHEMA,
    LIBRARY_SCHEMA,
    DOWNLOADS_SCHEMA,
    UPLOADS_SCHEMA,
    LOUDNESS_SCHEMA,
];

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
                if let Some(data) = setup::Home::here().and_then(setup::Home::data) {
                    let music = data.join("downloads");
                    return Ok((data, music));
                }
                let music = dirs::audio_dir().or_else(dirs::home_dir);
                Ok((
                    // Never where it is installed to: that goes when it is
                    // uninstalled. See `packaging/pack.ps1`.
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

/// All the files there were: the user's own, and what was downloaded.
type Metered = (Arc<Songs>, Arc<[Arc<Downloaded>]>);

pub struct Engine {
    // The order matters: they are dropped one after the other. The player hands
    // the last reports to the service and what was heard to the records; all of
    // them write to the database, which writes what is left when it goes.
    player: Player,
    /// Of who is signed in.
    uploads: Mutex<Option<Uploads>>,
    downloads: Arc<Downloads>,
    local: Arc<Library>,
    /// Knows how loud the files are.
    meter: Arc<Meter>,
    /// The files it was given last.
    metered: Mutex<Option<Metered>>,
    backend: Arc<dyn Backend>,
    connection: Arc<dyn Connection>,
    pictures: Arc<Pictures>,
    account: Mutex<Option<Account>>,
    /// Of the account, or of nobody.
    profile: Arc<Mutex<Profile>>,
    /// The queue that was written down last. Held while the queue and the
    /// profile it is kept in change together.
    kept: Mutex<Option<Arc<Queue>>>,
    line: Arc<Line>,
    applied: Mutex<Applied>,
    files: Arc<Files>,
    /// What the music library goes by.
    library_options: Mutex<LibraryOptions>,
    /// Songs that are all there in a better quality than their files have.
    better: Receiver<Better>,
    /// Looks up where the service's own client puts its downloads.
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

/// What was downloaded is not the user's own music as well. All else in the
/// folder of the downloads is.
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

/// The downloads, once their records are read.
async fn loaded(downloads: &Downloads) -> Arc<DownloadsState> {
    let mut watch = downloads.watch();
    while !downloads.state().loaded && watch.changed().await {}
    downloads.state()
}

#[derive(Clone)]
enum Official {
    OfThisMachine,
    /// A folder that is as good as that of the client, if it is there.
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

/// The player, on the devices of this computer or on none.
fn start_player(source: &Source, config: Config) -> std::result::Result<Player, OutputError> {
    match source {
        Source::Service => Player::new(config),
        #[cfg(feature = "devtools")]
        Source::Quiet(_) => Player::with_host(|| Ok(lapis_fixtures::Silence::default()), config),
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
        let database = Database::open(dir.join("lapis.db"), SCHEMAS);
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
            log::warn!("what is played goes unreported: {error}");
        }
        let queue = queue::restore(&profile).await;

        // Until there is a window, nobody knows on which screen.
        let display_scale = 1.0;
        let downloads = Arc::new(Downloads::open(DownloadsConfig {
            database: database.clone(),
            sound: backend.clone(),
            catalog: backend.clone(),
            cloud: backend.clone(),
            pictures: pictures.fetch(),
            settings: settings::downloads(&settings.downloads, &ground.music, display_scale),
        }));
        let library_options = library_options(&*loaded(&downloads).await);
        let local = Arc::new(Library::open(
            database.clone(),
            ground.preferences.clone(),
            library_options.clone(),
        ));
        let meter = Arc::new(Meter::open(database.clone()));
        let files = Arc::new(Files {
            library: local.clone(),
            downloads: downloads.clone(),
            meter: meter.clone(),
        });
        let (better, has_better) = async_channel::unbounded();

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
                // Fails only when the engine is about to be gone.
                let _ = better.try_send(song);
            })),
            on_heard: Some(note_plays(profile.clone())),
            queue,
            settings: settings::player(&settings),
        };
        let player = start_player(&source, config)
            .map_err(|error| Error::new(ErrorKind::NoOutput, error.to_string()))?;

        let engine = Self {
            kept: Mutex::new(Some(player.snapshot().queue)),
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
            applied: Mutex::new(Applied {
                settings,
                backup,
                display_scale,
            }),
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

    /// Tells when the engine is gone and nobody has its records open any more.
    #[cfg(all(test, feature = "devtools"))]
    pub fn closed(&self) -> impl Future<Output = ()> + use<> {
        self.store.closed()
    }

    /// Who is signed in.
    pub fn account(&self) -> Option<Account> {
        lock(&self.account).clone()
    }

    /// For what goes on by itself. To ask for something there is
    /// [`Self::ask`].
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

    /// Has the player know what was downloaded, and the music library leave that
    /// alone. To be called when the downloads tell about a change. Goes through
    /// all of them.
    pub fn follow_downloads(&self) {
        self.follow_files();
        let options = library_options(&self.downloads.state());
        let mut last = lock(&self.library_options);
        if *last != options {
            *last = options.clone();
            self.local.set_options(options);
        }
    }

    /// Has the player know which songs there are files of. To be called when
    /// the music library tells about a change.
    pub fn follow_files(&self) {
        self.player.files_changed();
    }

    /// The file that plays for a song or an episode of the service. Can be
    /// asked for every row of a long list.
    pub fn file_of(&self, track: Track) -> Option<OwnFile> {
        self.files.of(track)
    }

    /// Downloads what there is no file of yet.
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

    /// Where the service's own client puts its downloads; `None` if that cannot
    /// be told.
    pub fn official_folder(&self) -> impl Future<Output = Option<OfficialFolder>> + use<> {
        self.official.clone().find()
    }

    /// Songs that play in a better quality than their files have. For
    /// [`Self::keep_better`].
    pub fn better(&self) -> Receiver<Better> {
        self.better.clone()
    }

    /// Puts a song that was loaded to be played in the place of its file, if
    /// the user wants that and the service lets them have it. `song` is what
    /// that says about it now.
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

    /// The records of who is signed in now. Not to be kept: it stays with that
    /// account.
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
