//! What every page reaches for, and what keeps the engine going: the interface
//! and the engine meet here and nowhere else.
//!
//! A page gets data from [`Services::engine`], and shares what others may have
//! already through the entities. The entities notify; the engine only tells
//! that something has changed, and is followed here.

use std::sync::Arc;

use async_channel::{Receiver, Sender};
use gpui::{App, AppContext as _, Context, Entity, Global, Task};
use gpui_base::ReduceMotionPreference;
use lapis_disk::Watch;
use lapis_model::{Account, Answer, Backend, Error, SessionEnd, Track};
use lapis_store::{
    CacheKey, Settings,
    settings::{Accent, Appearance, Motion, TextSize, Theme},
};
use lapis_ui::{AppearanceMode, ColorScheme, IconName, Looks, Toast, ToastTone, toast};

use crate::{
    arrangement::Arrangement,
    artwork::ArtworkCache,
    collection::{self, Collection},
    desktop,
    engine::{Change, Changed, Engine, Notice},
    episodes::Episodes,
    keys,
    library::Library,
    listened::Listened,
    login,
    lyrics::CurrentLyrics,
    navigator,
    network::Network,
    onboarding,
    pages::files::download_folder,
    playback::Playback,
    roaming,
    search::History,
    settings,
    songs::Songs,
    thumbs::Thumbs,
    updates,
};

pub struct Services {
    /// Not to be kept: whoever has it when the program ends keeps the engine
    /// from ending in order.
    pub engine: Arc<Engine>,
    /// Change them with [`Engine::preferences`]; whoever goes by them is told.
    pub settings: Entity<Arc<Settings>>,
    /// The account, its playlists, what it likes.
    pub library: Entity<Library>,
    /// Its albums, artists and podcasts, once somebody asks for them.
    pub collection: Entity<Collection>,
    /// The songs and the episodes known so far.
    pub songs: Entity<Songs>,
    pub episodes: Entity<Episodes>,
    /// The episodes the account likes.
    pub thumbs: Entity<Thumbs>,
    /// How far the episodes were heard.
    pub listened: Entity<Listened>,
    pub artwork: Entity<ArtworkCache>,
    /// What plays.
    pub playback: Entity<Playback>,
    /// The words of what plays.
    pub lyrics: Entity<CurrentLyrics>,
    pub network: Entity<Network>,
    /// What was searched for before.
    pub searches: Entity<History>,
    /// How the user has arranged the sidebar.
    pub arrangement: Entity<Arrangement>,
    changes: Sender<Change>,
    era: usize,
}

impl Global for Services {}

impl Services {
    /// The way to ask the service something; see [`Engine::ask`].
    pub fn ask<T: 'static>(&self, ask: impl FnOnce(&Arc<dyn Backend>) -> Answer<T>) -> Answer<T> {
        self.engine.ask(ask)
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
    follow(&settings, engine.watch_settings(), cx, |settings, cx| {
        let now = services(cx).engine.preferences().get();
        if now != *settings {
            *settings = now;
            cx.notify();
        }
    });
    let playback = cx.new(|_| Playback::new(&engine));
    follow(&playback, engine.player().watch(), cx, Playback::follow);
    // What a file on this machine is called comes with the library.
    follow(&playback, engine.watch_local(), cx, |playback, cx| {
        if matches!(playback.track(), Some(Track::File(_))) {
            playback.look_up(cx);
            cx.notify();
        }
    });
    let network = cx.new(|_| Network::new());
    follow(&network, engine.watch_network(), cx, Network::follow);
    let lyrics = cx.new(|_| CurrentLyrics::new());
    let arrangement = cx.new(|_| Arrangement::new());
    let services = Services {
        settings,
        library: cx.new(|_| Library::new(engine.account())),
        collection: cx.new(|_| Collection::default()),
        songs: cx.new(|_| Songs::new()),
        episodes: cx.new(|_| Episodes::new()),
        thumbs: cx.new(|_| Thumbs::default()),
        listened: cx.new(|_| Listened::default()),
        artwork: cx.new(|_| ArtworkCache::new()),
        playback: playback.clone(),
        lyrics: lyrics.clone(),
        network: network.clone(),
        searches: cx.new(|_| History::new()),
        arrangement: arrangement.clone(),
        changes,
        era: 0,
        engine,
    };
    let engine = services.engine.clone();
    let library = services.library.clone();
    let searches = services.searches.clone();
    let collection = services.collection.clone();
    let thumbs = services.thumbs.clone();
    let settings = services.settings.clone();
    let listened = services.listened.clone();
    cx.set_global(services);

    keep_records(&engine, cx);
    apply_motion(cx);
    cx.observe(&settings, |settings, cx| {
        keys::bind(settings.read(cx).clone(), cx);
        apply_motion(cx);
        apply_looks(cx);
    })
    .detach();
    cx.observe(&network, |network, cx| {
        if !network.read(cx).is_offline() {
            reconnected(cx);
        }
    })
    .detach();
    follow_account(&engine, happened, cx);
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
    playback.update(cx, |playback, cx| playback.start(cx));
    thumbs.update(cx, Thumbs::follow);
    listened.update(cx, Listened::follow);
    lyrics.update(cx, |lyrics, cx| lyrics.start(&playback, cx));
}

#[cfg(feature = "devtools")]
pub fn are_installed(cx: &App) -> bool {
    cx.has_global::<Services>()
}

/// For closing it once the interface is gone. `None` if it never came to run.
pub fn engine(cx: &App) -> Option<Arc<Engine>> {
    let services = cx.try_global::<Services>()?;
    Some(services.engine.clone())
}

/// Has the account signed in, or out. It is done in the background, and
/// everything that is on screen follows.
pub fn change_account(change: Change, cx: &App) {
    // Fails only when the program is about to end.
    let _ = services(cx).changes.try_send(change);
}

/// The name in the cache for when the account was last seen.
const SEEN: &str = "account-seen";

/// Asks the service who is signed in now and what they may do, and has
/// everything follow.
pub fn refresh_account(cx: &App) -> Task<Result<(), Error>> {
    let answer = services(cx).ask(|it| it.refresh_account());
    let profile = services(cx).engine.profile();
    cx.spawn(async move |cx| {
        let error = match answer.await {
            Ok(account) => {
                cx.update(|cx| {
                    change_account(Change::Refreshed(account), cx);
                    note_seen(cx);
                });
                return Ok(());
            }
            Err(error) => error,
        };
        log::warn!("the account may have changed: {error}");
        let kept = profile.cached(CacheKey::<()>::other(SEEN)).await;
        let kept = kept.ok().flatten().map(|kept| kept.saved_at);
        cx.update(|cx| {
            let library = services(cx).library.clone();
            library.update(cx, |library, cx| {
                let at = library.seen_at().or(kept);
                library.set_seen_at(at, cx);
            });
        });
        Err(error)
    })
}

fn note_seen(cx: &mut App) {
    let services = services(cx);
    let library = services.library.clone();
    // It is written whether or not anybody waits.
    drop(services.engine.profile().cache(CacheKey::other(SEEN), ()));
    let now = jiff::Timestamp::now().as_millisecond();
    library.update(cx, |library, cx| library.set_seen_at(Some(now), cx));
}

/// Has things move as much as the user wants them to, or as the system says.
/// It does not tell when that changes, so call this whenever it may have.
pub fn apply_motion(cx: &mut App) {
    let preference = match services(cx).settings.read(cx).appearance.motion {
        Motion::System => ReduceMotionPreference::System,
        Motion::Full => ReduceMotionPreference::Allow,
        Motion::Reduced => ReduceMotionPreference::Reduce,
    };
    gpui_base::set_reduce_motion_preference(preference, cx);
}

/// The colours and the size of words the user has chosen.
pub fn looks(settings: &Appearance) -> Looks {
    let mode = match settings.theme {
        Theme::System => AppearanceMode::System,
        Theme::Light => AppearanceMode::Light,
        Theme::Dark => AppearanceMode::Dark,
    };
    let scheme = match settings.accent {
        Accent::Coral => ColorScheme::CORAL,
        Accent::Orange => ColorScheme::ORANGE,
        Accent::Amber => ColorScheme::AMBER,
        Accent::Green => ColorScheme::GREEN,
        Accent::Teal => ColorScheme::TEAL,
        Accent::Blue => ColorScheme::BLUE,
        Accent::Violet => ColorScheme::VIOLET,
        Accent::Pink => ColorScheme::PINK,
        Accent::Graphite => ColorScheme::GRAPHITE,
    };
    let text_scale = match settings.text_size {
        TextSize::Small => 0.93,
        TextSize::Standard => 1.,
        TextSize::Large => 1.09,
        TextSize::ExtraLarge => 1.18,
    };
    Looks {
        mode,
        scheme,
        text_scale,
    }
}

struct Applied(Looks);

impl Global for Applied {}

/// Has everything look as the user has chosen.
pub fn apply_looks(cx: &mut App) {
    let looks = looks(&services(cx).engine.preferences().get().appearance);
    // Most changes of the settings are none of the looks.
    if cx.try_global::<Applied>().is_some_and(|it| it.0 == looks) {
        return;
    }
    let is_first = !cx.has_global::<Applied>();
    cx.set_global(Applied(looks));
    let is_chosen_now = settings::is_open(cx) || onboarding::is_open(cx);
    if is_chosen_now && !is_first {
        lapis_ui::fade_to_looks(cx, looks);
    } else {
        lapis_ui::set_looks(cx, looks);
    }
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
    let collection = services.collection.clone();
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
    let (mut player, mut settings) = (engine.player().watch(), engine.watch_settings());
    let (for_queue, for_settings) = (Arc::downgrade(engine), Arc::downgrade(engine));
    cx.background_spawn(async move {
        while player.changed().await {
            let Some(engine) = for_queue.upgrade() else {
                return;
            };
            engine.keep_queue();
        }
    })
    .detach();
    let mut downloads = engine.downloads().watch();
    let for_downloads = Arc::downgrade(engine);
    cx.background_spawn(async move {
        while downloads.changed().await {
            let Some(engine) = for_downloads.upgrade() else {
                return;
            };
            engine.follow_downloads();
        }
    })
    .detach();
    let executor = cx.background_executor().clone();
    cx.background_spawn(async move {
        // The first time for what has changed since the engine was opened.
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

/// Has everything done that happens to the account, one after the other.
fn follow_account(engine: &Arc<Engine>, happened: Receiver<Change>, cx: &App) {
    let changes = services(cx).changes.clone();
    let backend = engine.backend();
    let mut ended = backend.session_ended();
    if engine.account().is_some() {
        refresh_account(cx).detach();
    }
    let engine = Arc::downgrade(engine);
    cx.spawn({
        let engine = engine.clone();
        async move |_| {
            // An error means that the service is gone.
            while let Ok(end) = ended.await {
                let next = engine.upgrade().map(|it| it.backend().session_ended());
                let (Some(next), Ok(())) = (next, changes.try_send(Change::Ended(end))) else {
                    return;
                };
                ended = next;
            }
        }
    })
    .detach();
    cx.spawn(async move |cx| {
        while let Ok(change) = happened.recv().await {
            let Some(engine) = engine.upgrade() else {
                return;
            };
            let end = match &change {
                Change::Ended(end) => Some((end.clone(), engine.account())),
                _ => None,
            };
            let is_other_device = matches!(change, Change::RandomDevice(_));
            let work = cx.background_spawn(async move { engine.change(change).await });
            let changed = work.await;
            let is_signed_out = matches!(changed, Changed::Account { .. });
            cx.update(|cx| {
                show(changed, end, cx);
                if is_other_device && is_signed_out {
                    let switched = Toast::new("设备标识已切换，请重新登录")
                        .icon(IconName::LogOut)
                        .action("登录", |_, cx| login::open(cx));
                    toast(cx, switched);
                }
            });
        }
    })
    .detach();
}

/// Brings the interface to where the account is.
fn show(changed: Changed, end: Option<(SessionEnd, Option<Account>)>, cx: &mut App) {
    match changed {
        Changed::Nothing => {}
        Changed::Failed(error) => {
            let failed = Toast::new("没能改成").description(crate::words::trouble(&error));
            toast(cx, failed.tone(ToastTone::Error));
        }
        Changed::Looks => {
            let account = services(cx).engine.account();
            let library = services(cx).library.clone();
            library.update(cx, |library, cx| library.set_account(account, cx));
        }
        Changed::Rights => {
            reload(cx);
            navigator::restart(None, cx);
        }
        Changed::Account { session_left } => {
            reload(cx);
            if services(cx).engine.account().is_some() {
                note_seen(cx);
            }
            navigator::restart(None, cx);
            if session_left {
                let left = Toast::new("退出了，但登录信息没能删掉，下次打开时可能还在");
                toast(cx, left.tone(ToastTone::Error));
            }
        }
    }
    if let Some((end, who)) = end {
        onboarding::after(cx, move |cx| login::session_ended(end, who, cx));
    }
}

fn words(notice: Notice) -> Toast {
    let toast = match notice {
        Notice::SettingsReplaced(old) => Toast::new("设置文件坏了，读不懂的部分换成了默认值")
            .description(format!("原来的文件留在 {}", old.display())),
        Notice::RecordsReplaced(old) => Toast::new("本机的记录坏了，换成了新的")
            .description(format!("原来的文件留在 {}", old.display())),
        Notice::RecordsUnusable => {
            Toast::new("本机的记录用不了").description("这次听到哪儿、搜过什么，关掉以后不会留下")
        }
        Notice::BadProxy => Toast::new("代理的地址或端口不对").description("改好之前不会连接网络"),
    };
    toast.tone(ToastTone::Error)
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use std::time::Duration;

    use gpui::TestAppContext;
    use lapis_model::EpisodeId;

    use super::*;
    use crate::asked::Asked;
    use crate::fixtures::Scene;
    use crate::made_up;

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
