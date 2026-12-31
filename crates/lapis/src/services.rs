//! The state shared by all pages, and the connection between the interface and
//! the engine.
//!
//! Pages request data through [`Services::engine`] and share it through the
//! entities. The engine only signals that something has changed; the code here
//! then updates the entities, which notify their observers.

use std::ops::Deref;
use std::sync::{Arc, Weak};

use async_channel::{Receiver, Sender};
use gpui::{App, AppContext as _, Context, Entity, Global};
use lapis_disk::Watch;
use lapis_model::{Answer, Backend, Track};
use lapis_store::Settings;
use lapis_ui::{IconName, ShownToast, Toast, ToastTone, show_toast, toast};

use crate::app::{
    keys, looks,
    network::{Back, Network},
    session, updates,
};
use crate::data::charts::Charts;
use crate::data::{
    ahead,
    arrangement::Arrangement,
    artwork::ArtworkCache,
    availability::SongChanges,
    choruses::Choruses,
    collection::{self, Collection},
    drive::Drive,
    library::Library,
    listened::Listened,
    messages::Inbox,
    own_files::OwnFiles,
    reviews::Reviews,
    scripts::Scripts,
    songs::Songs,
    thumbs::Thumbs,
};
use crate::desktop;
use crate::engine::{Change, Engine, Notice};
use crate::lyrics::CurrentLyrics;
use crate::pages::files::download_folder;
use crate::playing::{
    past_queues::{self, PastQueues},
    playback::Playback,
    roaming,
};
use crate::search::History;
use crate::settings::equalizer_name;
use crate::text::{app as text, settings_equalizer};
use crate::things::episodes::Episodes;

/// The engine, for immediate use. Do not keep a strong reference: it would
/// prevent the engine from closing properly when the program exits.
pub struct Running {
    engine: Arc<Engine>,
    /// See [`Services::is_example`].
    is_example: bool,
}

impl Running {
    /// A weak reference, for background tasks.
    pub fn weak(&self) -> Weak<Engine> {
        Arc::downgrade(&self.engine)
    }
}

impl Deref for Running {
    type Target = Engine;

    fn deref(&self) -> &Engine {
        debug_assert!(!self.is_example, "an example must not use the engine");
        &self.engine
    }
}

pub struct Services {
    pub engine: Running,
    /// Change them through [`Engine::preferences`]. Observers are notified.
    pub settings: Entity<Arc<Settings>>,
    /// The account, its playlists and its liked songs.
    pub library: Entity<Library>,
    /// The account's albums, artists and podcasts. Loaded on first use.
    pub collection: Entity<Collection>,
    pub charts: Entity<Charts>,
    pub choruses: Entity<Choruses>,
    pub reviews: Entity<Reviews>,
    /// The songs and episodes loaded so far.
    pub songs: Entity<Songs>,
    pub episodes: Entity<Episodes>,
    /// Songs of the account that became unavailable or available again.
    pub song_changes: Entity<SongChanges>,
    pub drive: Entity<Drive>,
    /// The episodes the account likes.
    pub thumbs: Entity<Thumbs>,
    /// See [`Engine::file_of`].
    pub own_files: Entity<OwnFiles>,
    /// Listening progress of the episodes.
    pub listened: Entity<Listened>,
    pub artwork: Entity<ArtworkCache>,
    pub playback: Entity<Playback>,
    pub past_queues: Entity<PastQueues>,
    /// The lyrics of the current track.
    pub lyrics: Entity<CurrentLyrics>,
    /// Which texts are Japanese; see [`scripts`](crate::data::scripts).
    pub scripts: Entity<Scripts>,
    pub network: Entity<Network>,
    /// The number of unread messages.
    pub inbox: Entity<Inbox>,
    /// The search history.
    pub searches: Entity<History>,
    /// The user's arrangement of the sidebar.
    pub arrangement: Entity<Arrangement>,
    /// Pending account changes; see [`session::change`].
    pub changes: Sender<Change>,
    era: usize,
}

impl Global for Services {}

/// The content for [`Services::example`].
pub struct Example {
    pub settings: Arc<Settings>,
    pub library: Library,
    pub charts: Charts,
    pub songs: Songs,
    pub artwork: ArtworkCache,
    pub playback: Playback,
    pub lyrics: CurrentLyrics,
    pub arrangement: Arrangement,
}

impl Services {
    /// Sends a request to the service; see [`Engine::ask`].
    pub fn ask<T: 'static>(&self, ask: impl FnOnce(&Arc<dyn Backend>) -> Answer<T>) -> Answer<T> {
        self.engine.ask(ask)
    }

    /// Services with example content, for display only. They do not play anything,
    /// send requests or save anything.
    pub fn example(content: Example, cx: &mut App) -> Self {
        let engine = services(cx).engine.engine.clone();
        Self::example_on(engine, content, cx)
    }

    /// Like [`Self::example`], for use before [`install`]. The engine is not used.
    pub fn example_on(engine: Arc<Engine>, content: Example, cx: &mut App) -> Self {
        let Example {
            settings,
            library,
            charts,
            songs,
            artwork,
            playback,
            lyrics,
            arrangement,
        } = content;
        Self {
            engine: Running {
                engine,
                is_example: true,
            },
            settings: cx.new(|_| settings),
            library: cx.new(|_| library),
            collection: cx.new(|_| Collection::default()),
            charts: cx.new(|_| charts),
            choruses: cx.new(|_| Choruses::default()),
            reviews: cx.new(|_| Reviews::default()),
            songs: cx.new(|_| songs),
            episodes: cx.new(|_| Episodes::new()),
            song_changes: cx.new(|_| SongChanges::new()),
            drive: cx.new(|_| Drive::default()),
            thumbs: cx.new(|_| Thumbs::default()),
            own_files: cx.new(|_| OwnFiles),
            listened: cx.new(|_| Listened::default()),
            artwork: cx.new(|_| artwork),
            playback: cx.new(|_| playback),
            past_queues: cx.new(|_| PastQueues::new()),
            lyrics: cx.new(|_| lyrics),
            scripts: cx.new(|_| Scripts::default()),
            network: cx.new(|_| Network::new()),
            inbox: cx.new(|_| Inbox::new()),
            searches: cx.new(|_| History::new()),
            arrangement: cx.new(|_| arrangement),
            // The receiver is dropped, so changes are ignored.
            changes: async_channel::unbounded().0,
            era: 0,
        }
    }

    /// Whether these services show example content. `engine` is then the engine of
    /// the application and must not be used.
    pub fn is_example(&self) -> bool {
        self.engine.is_example
    }

    /// Changes whenever the loaded data is discarded. Responses to requests from
    /// an earlier era belong to the previous account.
    pub fn era(&self) -> usize {
        self.era
    }
}

/// Panics before [`install`]. No page is drawn before that.
pub fn services(cx: &App) -> &Services {
    cx.global::<Services>()
}

/// Call this once, when the engine is running.
pub fn install(engine: Arc<Engine>, notices: Receiver<Notice>, cx: &mut App) {
    let (changes, happened) = async_channel::unbounded();
    let settings = cx.new(|_| engine.preferences().get());
    follow(
        &settings,
        engine.preferences().watch(),
        cx,
        |settings, cx| {
            let now = services(cx).engine.preferences().get();
            if now != *settings {
                *settings = now;
                cx.notify();
            }
        },
    );
    let playback = cx.new(|_| Playback::new(&engine));
    follow(&playback, engine.player().watch(), cx, Playback::follow);
    // The title of a local file comes from the local library.
    follow(&playback, engine.local().watch(), cx, |playback, cx| {
        if matches!(playback.track(), Some(Track::File(_))) {
            playback.look_up(cx);
            cx.notify();
        }
    });
    let network = cx.new(|_| Network::new());
    follow(&network, engine.watch_network(), cx, Network::follow);
    let own_files = cx.new(|_| OwnFiles);
    for watch in [engine.downloads().watch(), engine.local().watch()] {
        follow(&own_files, watch, cx, |_, cx| cx.notify());
    }
    let lyrics = cx.new(|_| CurrentLyrics::new());
    let scripts = cx.new(|_| Scripts::default());
    let arrangement = cx.new(|_| Arrangement::new());
    let services = Services {
        settings,
        library: cx.new(|_| Library::new(engine.account())),
        collection: cx.new(|_| Collection::default()),
        charts: cx.new(|_| Charts::default()),
        choruses: cx.new(|_| Choruses::default()),
        reviews: cx.new(|_| Reviews::default()),
        songs: cx.new(|_| Songs::new()),
        episodes: cx.new(|_| Episodes::new()),
        song_changes: cx.new(|_| SongChanges::new()),
        drive: cx.new(|_| Drive::default()),
        thumbs: cx.new(|_| Thumbs::default()),
        own_files,
        listened: cx.new(|_| Listened::default()),
        artwork: cx.new(|_| ArtworkCache::new()),
        playback: playback.clone(),
        past_queues: cx.new(|_| PastQueues::new()),
        lyrics: lyrics.clone(),
        scripts: scripts.clone(),
        network: network.clone(),
        inbox: cx.new(|_| Inbox::new()),
        searches: cx.new(|_| History::new()),
        arrangement: arrangement.clone(),
        changes,
        era: 0,
        engine: Running {
            engine: engine.clone(),
            is_example: false,
        },
    };
    let library = services.library.clone();
    let searches = services.searches.clone();
    let collection = services.collection.clone();
    let charts = services.charts.clone();
    let thumbs = services.thumbs.clone();
    let settings = services.settings.clone();
    let inbox = services.inbox.clone();
    let listened = services.listened.clone();
    let song_changes = services.song_changes.clone();
    let past_queues = services.past_queues.clone();
    cx.set_global(services);

    keep_records(&engine, cx);
    looks::apply_motion(cx);
    cx.observe(&settings, |settings, cx| {
        keys::bind(settings.read(cx).clone(), cx);
        looks::apply_motion(cx);
        looks::apply(cx);
    })
    .detach();
    cx.subscribe(&network, |_, _: &Back, cx| reconnected(cx))
        .detach();
    session::follow(&engine, happened, cx);
    desktop::autostart::start(cx);
    desktop::web_links::start(cx);
    updates::start(cx);
    download_folder::follow_moves(cx);
    cx.spawn(async move |cx| {
        let mut output_changed: Option<ShownToast> = None;
        while let Ok(notice) = notices.recv().await {
            let is_output = matches!(notice, Notice::OutputChanged { .. });
            let words = words(notice);
            cx.update(|cx| {
                if !is_output {
                    return toast(cx, words);
                }
                // Going through several devices only leaves the last message.
                if !output_changed.is_some_and(|shown| shown.replace(words.clone(), cx)) {
                    output_changed = Some(show_toast(cx, words));
                }
            });
        }
    })
    .detach();
    let replaced = engine.replaced_queues();
    cx.spawn(async move |cx| {
        while let Ok(replaced) = replaced.recv().await {
            cx.update(|cx| past_queues::replaced(replaced, cx));
        }
    })
    .detach();
    library.update(cx, |library, cx| library.reload(cx));
    let user = engine.account().map(|account| account.user.id);
    collection.update(cx, |collection, cx| collection.follow(user, cx));
    arrangement.update(cx, Arrangement::follow);
    searches.update(cx, History::follow);
    song_changes.update(cx, SongChanges::follow);
    past_queues.update(cx, PastQueues::start);
    collection::watch(cx);
    charts.update(cx, Charts::recall);
    ahead::start(cx);
    playback.update(cx, |playback, cx| playback.start(cx));
    thumbs.update(cx, Thumbs::follow);
    listened.update(cx, Listened::follow);
    inbox.update(cx, |inbox, cx| inbox.follow(user, cx));
    scripts.update(cx, |scripts, cx| scripts.follow(&lyrics, cx));
    lyrics.update(cx, |lyrics, cx| lyrics.start(&playback, cx));
}

/// Whether data that was loaded recently is used without requesting it again.
pub fn trusts_recent(cx: &App) -> bool {
    services(cx).settings.read(cx).service.trust_recent
}

/// The engine, to be closed after the interface. `None` if it never started.
pub fn engine(cx: &App) -> Option<Arc<Engine>> {
    let services = cx.try_global::<Services>()?;
    Some(services.engine.engine.clone())
}

/// Repeats the requests that failed while offline, and continues playback.
fn reconnected(cx: &mut App) {
    let services = services(cx);
    services.engine.player().reconnected();
    let artwork = services.artwork.clone();
    let (songs, episodes) = (services.songs.clone(), services.episodes.clone());
    let (library, collection) = (services.library.clone(), services.collection.clone());
    let inbox = services.inbox.clone();
    let (arrangement, thumbs) = (services.arrangement.clone(), services.thumbs.clone());
    artwork.update(cx, ArtworkCache::reconnected);
    songs.update(cx, Songs::retry);
    episodes.update(cx, Episodes::retry);
    library.update(cx, Library::reload);
    collection.update(cx, Collection::retry);
    arrangement.update(cx, Arrangement::retry);
    thumbs.update(cx, Thumbs::retry);
    inbox.update(cx, Inbox::ask);
}

/// Discards all loaded data and reloads what is always needed. The data of the
/// pages is discarded with them; see [`navigator::restart`].
pub fn reload(cx: &mut App) {
    cx.global_mut::<Services>().era += 1;
    let services = services(cx);
    let account = services.engine.account();
    let library = services.library.clone();
    let (songs, episodes) = (services.songs.clone(), services.episodes.clone());
    let (collection, charts) = (services.collection.clone(), services.charts.clone());
    let user = account.as_ref().map(|account| account.user.id);
    let (arrangement, thumbs) = (services.arrangement.clone(), services.thumbs.clone());
    let inbox = services.inbox.clone();
    let listened = services.listened.clone();
    let searches = services.searches.clone();
    let past_queues = services.past_queues.clone();
    let lyrics = services.lyrics.clone();
    let song_changes = services.song_changes.clone();
    let drive = services.drive.clone();
    let reviews = services.reviews.clone();
    reviews.update(cx, |reviews, _| reviews.clear());
    roaming::forget(cx);
    arrangement.update(cx, Arrangement::follow);
    searches.update(cx, History::follow);
    past_queues.update(cx, PastQueues::follow);
    songs.update(cx, Songs::clear);
    song_changes.update(cx, SongChanges::restart);
    drive.update(cx, |drive, _| drive.clear());
    episodes.update(cx, Episodes::clear);
    thumbs.update(cx, Thumbs::clear);
    listened.update(cx, Listened::clear);
    inbox.update(cx, |inbox, cx| inbox.follow(user, cx));
    charts.update(cx, |charts, _| charts.forget());
    collection.update(cx, |collection, cx| collection.follow(user, cx));
    library.update(cx, |library, cx| {
        library.set_account(account, cx);
        library.reload(cx);
    });
    lyrics.update(cx, CurrentLyrics::forget);
}

/// Calls `then` after every change, for as long as the entity exists.
fn follow<T: 'static>(
    entity: &Entity<T>,
    mut watch: Watch,
    cx: &App,
    mut then: impl FnMut(&mut T, &mut Context<T>) + 'static,
) {
    let entity = entity.downgrade();
    cx.spawn(
        async move |cx| {
            while watch.changed().await && entity.update(cx, &mut then).is_ok() {}
        },
    )
    .detach();
}

/// Saves the queue and applies settings and file changes, all in the background.
fn keep_records(engine: &Arc<Engine>, cx: &App) {
    let ways = [
        (engine.player().watch(), Engine::keep_queue as fn(&Engine)),
        (engine.downloads().watch(), Engine::follow_downloads),
        (engine.local().watch(), Engine::follow_files),
        (engine.downloads().watch(), Engine::measure_files),
        (engine.local().watch(), Engine::measure_files),
    ];
    for (mut watch, follow) in ways {
        let engine = Arc::downgrade(engine);
        cx.background_spawn(async move {
            // The first pass covers changes since the engine was opened.
            while let Some(engine) = engine.upgrade() {
                follow(&engine);
                drop(engine);
                if !watch.changed().await {
                    return;
                }
            }
        })
        .detach();
    }
    let better = engine.better();
    let for_better = Arc::downgrade(engine);
    cx.background_spawn(async move {
        while let Ok(better) = better.recv().await {
            let Track::Song(id) = better.track else {
                continue;
            };
            let Some(engine) = for_better.upgrade() else {
                return;
            };
            if !engine.preferences().get().downloads.upgrade_played {
                continue;
            }
            // The account's rights to the song may have changed since.
            let songs = engine.backend().songs(vec![id]);
            drop(engine);
            let song = match songs.await {
                Ok(songs) => songs.into_iter().find(|song| song.id == id),
                Err(error) => {
                    log::warn!("cannot upgrade the quality of a song: {error}");
                    None
                }
            };
            if let (Some(song), Some(engine)) = (song, for_better.upgrade()) {
                engine.keep_better(better, song);
            }
        }
    })
    .detach();
    let mut settings = engine.preferences().watch();
    let for_settings = Arc::downgrade(engine);
    let executor = cx.background_executor().clone();
    cx.background_spawn(async move {
        // As above, the first pass covers earlier changes.
        while let Some(engine) = for_settings.upgrade() {
            let work = engine.follow_settings();
            drop(engine);
            for answer in work {
                let answer = async move {
                    if let Err(error) = answer.await {
                        log::warn!("cannot apply a setting: {error}");
                    }
                };
                executor.spawn(answer).detach();
            }
            if !settings.changed().await {
                return;
            }
        }
    })
    .detach();
}

fn words(notice: Notice) -> Toast {
    let toast = match notice {
        Notice::SettingsReplaced(old) => {
            Toast::new(text::settings_replaced()).description(text::old_file(old.display()))
        }
        Notice::RecordsReplaced(old) => {
            Toast::new(text::records_replaced()).description(text::old_file(old.display()))
        }
        Notice::RecordsUnusable => {
            Toast::new(text::records_unusable()).description(text::records_unusable_text())
        }
        Notice::BadProxy => Toast::new(text::bad_proxy()).description(text::bad_proxy_text()),
        Notice::OutputChanged {
            device,
            volume,
            equalizer,
        } => {
            let equalizer = equalizer.map(|it| {
                if it.enabled {
                    equalizer_name(&it)
                } else {
                    settings_equalizer::turned_off().into()
                }
            });
            let words = match (volume, equalizer) {
                (Some(volume), Some(name)) => text::output_changed(device, volume, name),
                (Some(volume), None) => text::output_volume(device, volume),
                (None, name) => text::output_equalizer(device, name.unwrap_or_default()),
            };
            return Toast::new(words).icon(IconName::Volume2);
        }
    };
    toast.tone(ToastTone::Error)
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use std::time::Duration;

    use gpui::TestAppContext;
    use lapis_model::{EpisodeId, Origin, PlayState, SongId};
    use lapis_player::queue::{Candidate, Source};

    use super::*;
    use crate::data::asked::Asked;
    use crate::made_up;
    use lapis_fixtures::Scene;

    #[gpui::test]
    fn what_could_not_be_had_comes_with_the_network(cx: &mut TestAppContext) {
        const EPISODE: EpisodeId = EpisodeId(10_122);
        let world = made_up::start_in(Scene::Offline, cx);
        let section = cx.new(|cx| Asked::fleeting(|it| it.charts(), cx));
        let play_state = |cx: &App| services(cx).playback.read(cx).snapshot().state.clone();
        cx.update(|cx| {
            let thumbs = services(cx).thumbs.clone();
            thumbs.update(cx, |thumbs, cx| thumbs.want(EPISODE, cx));
            let episodes = services(cx).episodes.clone();
            episodes.update(cx, |it, cx| it.want([EPISODE].into_iter(), cx));
            let songs = lapis_fixtures::picks(SongId(100_000), 2).songs;
            let songs = songs.iter().map(Candidate::from);
            let list = Source {
                origin: Origin::Other,
                name: "list".into(),
                scene: lapis_model::Scene::Elsewhere,
            };
            let played = services(cx).engine.player().play(songs, None, list);
            assert_eq!(played, Ok(()));
        });
        // Requests for wanted items are sent after a short delay.
        cx.executor().advance_clock(Duration::from_secs(1));
        made_up::until(cx, "all the failures", |cx| {
            let library = services(cx).library.read(cx);
            library.playlists().error().is_some()
                && section.read(cx).load().error().is_some()
                && services(cx).thumbs.read(cx).has_failed(EPISODE)
                && services(cx).episodes.read(cx).get(EPISODE).is_some()
                && matches!(play_state(cx), PlayState::Failed(_))
        });

        world.backend.set_scene(Scene::Usual);
        // Failed requests are only retried after a while.
        let second = Duration::from_secs(1);
        made_up::until_in_time(cx, "all the answers", second, |cx| {
            let library = services(cx).library.read(cx);
            library.playlists().value().is_some()
                && library.liked().next().is_some()
                && section.read(cx).value().is_some()
                && services(cx).thumbs.read(cx).of(EPISODE).is_some()
                && services(cx).episodes.read(cx).item(EPISODE).is_some()
                && play_state(cx) == PlayState::Playing
        });
    }
}
