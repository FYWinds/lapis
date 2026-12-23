//! What every page reaches for, and what keeps the engine going: the interface
//! and the engine meet here and nowhere else.
//!
//! A page gets data from [`Services::engine`], and shares what others may have
//! already through the entities. The entities notify; the engine only tells
//! that something has changed, and is followed here.

use std::ops::Deref;
use std::sync::{Arc, Weak};

use async_channel::{Receiver, Sender};
use gpui::{App, AppContext as _, Context, Entity, Global};
use lapis_disk::Watch;
use lapis_model::{Answer, Backend, Track};
use lapis_store::Settings;
use lapis_ui::{Toast, ToastTone, toast};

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
    collection::{self, Collection},
    library::Library,
    listened::Listened,
    own_files::OwnFiles,
    scripts::Scripts,
    songs::Songs,
    thumbs::Thumbs,
};
use crate::desktop;
use crate::engine::{Change, Engine, Notice};
use crate::lyrics::CurrentLyrics;
use crate::pages::files::download_folder;
use crate::playing::{playback::Playback, roaming};
use crate::search::History;
use crate::text::app as text;
use crate::things::episodes::Episodes;

/// The engine, to be used at once. Whoever held on to it when the program ends
/// would keep it from ending in order.
pub struct Running {
    engine: Arc<Engine>,
    /// See [`Services::is_example`].
    is_example: bool,
}

impl Running {
    /// For what goes on in the background.
    pub fn weak(&self) -> Weak<Engine> {
        Arc::downgrade(&self.engine)
    }
}

impl Deref for Running {
    type Target = Engine;

    fn deref(&self) -> &Engine {
        debug_assert!(!self.is_example, "an example has nothing to do with it");
        &self.engine
    }
}

pub struct Services {
    pub engine: Running,
    /// Change them with [`Engine::preferences`]; whoever goes by them is told.
    pub settings: Entity<Arc<Settings>>,
    /// The account, its playlists, what it likes.
    pub library: Entity<Library>,
    /// Its albums, artists and podcasts, once somebody asks for them.
    pub collection: Entity<Collection>,
    pub charts: Entity<Charts>,
    /// The songs and the episodes known so far.
    pub songs: Entity<Songs>,
    pub episodes: Entity<Episodes>,
    /// The episodes the account likes.
    pub thumbs: Entity<Thumbs>,
    /// See [`Engine::file_of`].
    pub own_files: Entity<OwnFiles>,
    /// How far the episodes were heard.
    pub listened: Entity<Listened>,
    pub artwork: Entity<ArtworkCache>,
    /// What plays.
    pub playback: Entity<Playback>,
    /// The words of what plays.
    pub lyrics: Entity<CurrentLyrics>,
    /// Which texts are Japanese; see [`scripts`](crate::data::scripts).
    pub scripts: Entity<Scripts>,
    pub network: Entity<Network>,
    /// What was searched for before.
    pub searches: Entity<History>,
    /// How the user has arranged the sidebar.
    pub arrangement: Entity<Arrangement>,
    /// What is to happen to the account; see [`session::change`].
    pub changes: Sender<Change>,
    era: usize,
}

impl Global for Services {}

/// What [`Services::example`] shows.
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
    /// The way to ask the service something; see [`Engine::ask`].
    pub fn ask<T: 'static>(&self, ask: impl FnOnce(&Arc<dyn Backend>) -> Answer<T>) -> Answer<T> {
        self.engine.ask(ask)
    }

    /// The same for pages with content that is made up, only to be looked at.
    /// Nothing of it plays, nobody is asked for more, and nothing is kept.
    pub fn example(content: Example, cx: &mut App) -> Self {
        let engine = services(cx).engine.engine.clone();
        Self::example_on(engine, content, cx)
    }

    /// The same where there are no others, with an engine that nobody uses.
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
            songs: cx.new(|_| songs),
            episodes: cx.new(|_| Episodes::new()),
            thumbs: cx.new(|_| Thumbs::default()),
            own_files: cx.new(|_| OwnFiles),
            listened: cx.new(|_| Listened::default()),
            artwork: cx.new(|_| artwork),
            playback: cx.new(|_| playback),
            lyrics: cx.new(|_| lyrics),
            scripts: cx.new(|_| Scripts::default()),
            network: cx.new(|_| Network::new()),
            searches: cx.new(|_| History::new()),
            arrangement: cx.new(|_| arrangement),
            // Nobody listens.
            changes: async_channel::unbounded().0,
            era: 0,
        }
    }

    /// Whether the content is made up. The engine is that of the application,
    /// and is not to be touched then.
    pub fn is_example(&self) -> bool {
        self.engine.is_example
    }

    /// Another one once everything that was loaded is forgotten. Answers to
    /// questions from before are about an account that has left.
    pub fn era(&self) -> usize {
        self.era
    }
}

/// Only after [`install`]. No page is drawn before that.
pub fn services(cx: &App) -> &Services {
    cx.global::<Services>()
}

/// Call once, when the engine runs.
pub fn install(engine: Engine, notices: Receiver<Notice>, cx: &mut App) {
    let engine = Arc::new(engine);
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
    // What a file on this machine is called comes with the library.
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
        songs: cx.new(|_| Songs::new()),
        episodes: cx.new(|_| Episodes::new()),
        thumbs: cx.new(|_| Thumbs::default()),
        own_files,
        listened: cx.new(|_| Listened::default()),
        artwork: cx.new(|_| ArtworkCache::new()),
        playback: playback.clone(),
        lyrics: lyrics.clone(),
        scripts: scripts.clone(),
        network: network.clone(),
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
    let listened = services.listened.clone();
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
    updates::start(cx);
    download_folder::follow_moves(cx);
    cx.spawn(async move |cx| {
        while let Ok(notice) = notices.recv().await {
            cx.update(|cx| toast(cx, words(notice)));
        }
    })
    .detach();
    library.update(cx, |library, cx| library.reload(cx));
    let user = engine.account().map(|account| account.user.id);
    collection.update(cx, |collection, cx| collection.follow(user, cx));
    arrangement.update(cx, Arrangement::follow);
    searches.update(cx, History::follow);
    collection::watch(cx);
    charts.update(cx, Charts::recall);
    ahead::start(cx);
    playback.update(cx, |playback, cx| playback.start(cx));
    thumbs.update(cx, Thumbs::follow);
    listened.update(cx, Listened::follow);
    scripts.update(cx, |scripts, cx| scripts.follow(&lyrics, cx));
    lyrics.update(cx, |lyrics, cx| lyrics.start(&playback, cx));
}

/// Whether what was asked for a short time ago need not be asked for again.
pub fn trusts_recent(cx: &App) -> bool {
    services(cx).settings.read(cx).service.trust_recent
}

/// For closing it once the interface is gone. `None` if it never came to run.
pub fn engine(cx: &App) -> Option<Arc<Engine>> {
    let services = cx.try_global::<Services>()?;
    Some(services.engine.engine.clone())
}

/// Asks again for what could not be had without the network.
fn reconnected(cx: &mut App) {
    let services = services(cx);
    let artwork = services.artwork.clone();
    let (songs, episodes) = (services.songs.clone(), services.episodes.clone());
    let (library, collection) = (services.library.clone(), services.collection.clone());
    let (arrangement, thumbs) = (services.arrangement.clone(), services.thumbs.clone());
    artwork.update(cx, ArtworkCache::reconnected);
    songs.update(cx, Songs::retry);
    episodes.update(cx, Episodes::retry);
    library.update(cx, Library::reload);
    collection.update(cx, Collection::retry);
    arrangement.update(cx, Arrangement::retry);
    thumbs.update(cx, Thumbs::retry);
}

/// Forgets everything that was loaded, and asks for what is always there
/// again. What the pages have goes with them; see [`navigator::restart`].
pub fn reload(cx: &mut App) {
    cx.global_mut::<Services>().era += 1;
    let services = services(cx);
    let account = services.engine.account();
    let library = services.library.clone();
    let (songs, episodes) = (services.songs.clone(), services.episodes.clone());
    let (collection, charts) = (services.collection.clone(), services.charts.clone());
    let user = account.as_ref().map(|account| account.user.id);
    let (arrangement, thumbs) = (services.arrangement.clone(), services.thumbs.clone());
    let listened = services.listened.clone();
    let searches = services.searches.clone();
    let lyrics = services.lyrics.clone();
    roaming::forget(cx);
    arrangement.update(cx, Arrangement::follow);
    searches.update(cx, History::follow);
    songs.update(cx, Songs::clear);
    episodes.update(cx, Episodes::clear);
    thumbs.update(cx, Thumbs::clear);
    listened.update(cx, Listened::clear);
    charts.update(cx, |charts, _| charts.forget());
    collection.update(cx, |collection, cx| collection.follow(user, cx));
    library.update(cx, |library, cx| {
        library.set_account(account, cx);
        library.reload(cx);
    });
    lyrics.update(cx, CurrentLyrics::forget);
}

/// Calls `then` whenever there is a change, as long as the entity is there.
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

/// Has the queue written down and the settings obeyed, away from the interface.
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
            // The first time for what has changed since the engine was opened.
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
            // What the account may do with it can be another thing by now.
            let songs = engine.backend().songs(vec![id]);
            drop(engine);
            let song = match songs.await {
                Ok(songs) => songs.into_iter().find(|song| song.id == id),
                Err(error) => {
                    log::warn!("a song stays in the quality it has: {error}");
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
        // The first time as above.
        while let Some(engine) = for_settings.upgrade() {
            let work = engine.follow_settings();
            drop(engine);
            for answer in work {
                let answer = async move {
                    if let Err(error) = answer.await {
                        log::warn!("a setting was not taken: {error}");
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
    };
    toast.tone(ToastTone::Error)
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use std::time::Duration;

    use gpui::TestAppContext;
    use lapis_model::EpisodeId;

    use super::*;
    use crate::data::asked::Asked;
    use crate::made_up;
    use lapis_fixtures::Scene;

    #[gpui::test]
    fn what_could_not_be_had_comes_with_the_network(cx: &mut TestAppContext) {
        const EPISODE: EpisodeId = EpisodeId(10_122);
        let world = made_up::start_in(Scene::Offline, cx);
        let section = cx.new(|cx| Asked::fleeting(|it| it.charts(), cx));
        cx.update(|cx| {
            let thumbs = services(cx).thumbs.clone();
            thumbs.update(cx, |thumbs, cx| thumbs.want(EPISODE, cx));
            let episodes = services(cx).episodes.clone();
            episodes.update(cx, |it, cx| it.want([EPISODE].into_iter(), cx));
        });
        // Then what is wanted is asked for.
        cx.executor().advance_clock(Duration::from_secs(1));
        made_up::until(cx, "all the failures", |cx| {
            let library = services(cx).library.read(cx);
            library.playlists().error().is_some()
                && section.read(cx).load().error().is_some()
                && services(cx).thumbs.read(cx).has_failed(EPISODE)
                && services(cx).episodes.read(cx).get(EPISODE).is_some()
        });

        world.backend.set_scene(Scene::Usual);
        // Then it is tried again.
        cx.executor().advance_clock(Duration::from_secs(16));
        made_up::until(cx, "all the answers", |cx| {
            let library = services(cx).library.read(cx);
            library.playlists().value().is_some()
                && library.liked().next().is_some()
                && section.read(cx).value().is_some()
                && services(cx).thumbs.read(cx).of(EPISODE).is_some()
                && services(cx).episodes.read(cx).item(EPISODE).is_some()
        });
    }
}
