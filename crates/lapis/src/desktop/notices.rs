//! Notifications about new songs, finished downloads and the results of likes,
//! shown while the main window is not in front.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use async_channel::Sender;
use gpui::{App, AppContext as _, AsyncApp, Global, SharedString, Task};
use lapis_files::{DownloadId, DownloadsState, Item};
use lapis_model::{Artwork, SongId, Track};
use lapis_ui::{LogoPaint, LogoPicture};

use super::{
    Desktop, Event, Shown,
    toast::{self, Notifier, Press, Toast, Toasts},
};
use crate::app::looks;
use crate::data::{artwork, switch::LikeRefused};
use crate::playing::now::{self, Now};
use crate::services::services;
use crate::shell::{navigator, route::Route};
use crate::text::{common, desktop as text};

/// The ID under which the system stores everything about lapis. A development
/// build must not overwrite the data of an installed one.
pub const APP_ID: &str = if cfg!(feature = "devtools") {
    "FYWinds.Lapis.Dev"
} else {
    "FYWinds.Lapis"
};

/// Maximum wait for the cover before a song is announced without it.
const COVER_TAKES: Duration = Duration::from_secs(3);
/// The same for the result of a like, which should follow the key at once.
const LIKED_COVER_TAKES: Duration = Duration::from_millis(500);
/// How long the result of a like stays in the notification center.
const LIKED_LASTS: Duration = Duration::from_secs(10);

/// A song or an episode with the like state that was chosen for it.
struct Liked {
    /// [`Track::Song`] for local files too.
    id: Track,
    liked: bool,
    track: super::Track,
}

#[derive(Default)]
pub struct Notices {
    /// Created with the first notification.
    toasts: Option<Arc<dyn Notifier>>,
    /// The logo registered with the system, or being registered.
    logo: Option<LogoPaint>,
    is_logo_coming: bool,
    /// The last track seen.
    track: Option<Track>,
    /// The track has changed and has not started playing yet.
    is_new: bool,
    /// Counts the covers. They alternate between two files, because the system
    /// may still be reading the last one.
    covers: usize,
    /// What the like button in the song notification does, even if another track
    /// is playing by the time it is pressed.
    like: Option<(SongId, Liked)>,
    announcing: Option<Task<()>>,
    /// Likes made here that the service may still reject.
    sent: Vec<Liked>,
    /// Shows the result of the last like.
    replying: Option<Task<()>>,
}

impl Global for Notices {}

/// Call once, after the services are set up.
pub fn start(cx: &mut App) {
    cx.set_global(Notices::default());
    let (library, thumbs) = {
        let services = services(cx);
        (services.library.clone(), services.thumbs.clone())
    };
    cx.subscribe(&library, |_, refused, cx| like_refused(refused, cx))
        .detach();
    cx.subscribe(&thumbs, |_, refused, cx| like_refused(refused, cx))
        .detach();
    watch_downloads(cx);
}

fn notices(cx: &mut App) -> Option<&mut Notices> {
    cx.has_global::<Notices>().then(|| cx.global_mut())
}

fn is_in_front(cx: &App) -> bool {
    let desktop = cx.try_global::<Desktop>();
    desktop.is_some_and(|desktop| desktop.handle.is_in_front())
}

/// Call when the playback state has changed.
pub fn follow(shown: &Shown, cx: &mut App) {
    let Some(now) = &shown.now else {
        return;
    };
    let Some(notices) = notices(cx) else {
        return;
    };
    if notices.track != Some(now.track) {
        // The first track is restored from the last session, so it is not new.
        notices.is_new = notices.track.is_some();
        notices.track = Some(now.track);
        notices.announcing = None;
    }
    if !(notices.is_new && shown.buttons.is_playing()) {
        return;
    }
    notices.is_new = false;
    if services(cx).settings.read(cx).system.notify_song && !is_in_front(cx) {
        announce(cx);
    }
}

fn announce(cx: &mut App) {
    let Some(now) = Now::get(cx) else {
        return;
    };
    let artwork = now.artwork.clone();
    // The like state may be loaded while the cover is.
    let announcing = show(&artwork, COVER_TAKES, move |cx| Said::about(&now, cx), cx);
    if let Some(notices) = notices(cx) {
        notices.announcing = Some(announcing);
    }
}

/// Shows a notification with a cover once that is loaded, or without it after
/// `takes`. Calls `say` for the content right before.
fn show(
    artwork: &Artwork,
    takes: Duration,
    say: impl FnOnce(&mut App) -> Option<Said> + 'static,
    cx: &App,
) -> Task<()> {
    let file = artwork::file(artwork, 300, cx);
    let background = cx.background_executor().clone();
    cx.spawn(async move |cx| {
        let picture = background.spawn(async move { artwork::square_jpeg(&file.await.ok()?) });
        let late = background.timer(takes);
        let picture = futures_lite::future::or(picture, async {
            late.await;
            None
        });
        let picture = picture.await;
        let Some((toasts, folder)) = toasts(cx).await else {
            return;
        };
        let Some(said) = cx.update(say) else {
            return;
        };
        let cover = picture.and_then(|picture| {
            let number = cx.update(|cx| {
                let notices = notices(cx)?;
                notices.covers += 1;
                Some(notices.covers % 2)
            })?;
            let name = format!("{}-{number}.jpg", said.about.name());
            Some((folder.join(name), picture))
        });
        let shown = background.spawn(async move {
            let cover = cover.and_then(|(path, picture)| {
                let written = std::fs::write(&path, picture);
                written.is_ok().then_some(path)
            });
            toasts.show(&said.toast(cover.as_deref()))
        });
        if let Err(error) = shown.await {
            log::warn!("cannot show a notification: {error}");
        }
    })
}

struct Said {
    about: Press,
    title: SharedString,
    body: String,
    note: SharedString,
    buttons: Vec<(&'static str, Press)>,
    lasts: Duration,
}

impl Said {
    fn about(now: &Now, cx: &mut App) -> Option<Self> {
        let liked = now.is_liked(cx);
        let mut buttons = Vec::new();
        let body = if now.is_episode() {
            buttons.push((common::leap_back(), Press::Back));
            buttons.push((common::leap_on(), Press::On));
            now.origin().to_string()
        } else {
            if let Some(liked) = liked {
                let label = if liked {
                    common::unlike()
                } else {
                    common::like()
                };
                buttons.push((label, Press::Like));
            }
            buttons.push((common::next(), Press::On));
            let parts = [now.by_text().text().clone(), now.origin()];
            let parts: Vec<_> = parts.iter().filter(|part| !part.is_empty()).collect();
            let parts: Vec<&str> = parts.into_iter().map(AsRef::as_ref).collect();
            parts.join(" · ")
        };
        notices(cx)?.like = now.song.zip(liked).map(|(song, liked)| {
            let like = Liked {
                id: Track::Song(song),
                liked: !liked,
                track: super::Track::of(now),
            };
            (song, like)
        });
        Some(Self {
            about: Press::Song,
            title: now.title.text().clone(),
            body,
            note: SharedString::default(),
            buttons,
            lasts: Duration::from_secs(300),
        })
    }

    fn toast<'a>(&'a self, cover: Option<&'a Path>) -> Toast<'a> {
        Toast {
            about: self.about,
            title: &self.title,
            body: &self.body,
            note: &self.note,
            cover,
            buttons: &self.buttons,
            lasts: self.lasts,
        }
    }
}

/// Returns the notifier, created on first use, and the folder for its images.
/// `None` if the system does not support notifications.
async fn toasts(cx: &mut AsyncApp) -> Option<(Arc<dyn Notifier>, PathBuf)> {
    let folder = cx.update(|cx| services(cx).engine.dir().join("notices"));
    if let Some(toasts) = cx.update(|cx| notices(cx)?.toasts.clone()) {
        return Some((toasts, folder));
    }
    let (events, paint) = cx.update(|cx| {
        let events = cx.global::<Desktop>().events.0.clone();
        (events, looks::logo(cx))
    });
    let place = folder.clone();
    let made = cx
        .background_executor()
        .spawn(async move { register(&place, paint, events) });
    let toasts = match made.await {
        Ok(toasts) => Arc::new(toasts) as Arc<dyn Notifier>,
        Err(error) => {
            log::warn!("cannot set up notifications: {error}");
            return None;
        }
    };
    cx.update(|cx| {
        if let Some(notices) = notices(cx) {
            notices.toasts = Some(toasts.clone());
            notices.logo = Some(paint);
        }
        show_logo(cx);
    });
    Some((toasts, folder))
}

fn register(
    folder: &Path,
    paint: LogoPaint,
    events: Sender<Event>,
) -> windows::core::Result<Toasts> {
    std::fs::create_dir_all(folder)?;
    // No notification that uses the old images is left.
    for file in std::fs::read_dir(folder)?.flatten() {
        _ = std::fs::remove_file(file.path());
    }
    introduce(folder, paint)?;
    Toasts::new(APP_ID, events)
}

/// Registers the logo with the system. Every logo has its own file, because
/// earlier notifications may still be shown with another one.
fn introduce(folder: &Path, paint: LogoPaint) -> windows::core::Result<()> {
    let LogoPaint { mark, ground, .. } = paint;
    let name = format!("icon-{mark:?}-{ground:06x}.png");
    // The system only accepts absolute paths in its own notation.
    let path = std::path::absolute(folder.join(name))?;
    match LogoPicture::new(paint, 256) {
        Some(picture) => std::fs::write(&path, picture.png())?,
        None => std::fs::write(&path, include_bytes!("../../assets/lapis.png"))?,
    }
    toast::introduce(APP_ID, &path)
}

/// Updates the logo used in notifications.
pub fn show_logo(cx: &mut App) {
    let paint = looks::logo(cx);
    let folder = services(cx).engine.dir().join("notices");
    let Some(notices) = notices(cx) else {
        return;
    };
    // The logo is registered with the first notification, not before.
    if notices.toasts.is_none() || notices.is_logo_coming || notices.logo == Some(paint) {
        return;
    }
    notices.logo = Some(paint);
    notices.is_logo_coming = true;
    let told = cx.background_spawn(async move { introduce(&folder, paint) });
    cx.spawn(async move |cx| {
        if let Err(error) = told.await {
            log::warn!("cannot update the logo in notifications: {error}");
        }
        cx.update(|cx| {
            if let Some(notices) = self::notices(cx) {
                notices.is_logo_coming = false;
            }
            // The logo may have changed again in the meantime.
            show_logo(cx);
        });
    })
    .detach();
}

/// Handles the like button of a song notification.
pub fn like(cx: &mut App) {
    // Only once, because the label of the button does not change.
    if let Some((song, like)) = notices(cx).and_then(|notices| notices.like.take()) {
        let title = now::set_liked(song, like.liked, cx);
        reply(title, Some(&like.track), SharedString::default(), cx);
        expect_answer(like, cx);
    }
}

/// Toggles the like of the current track and shows the result, for the global
/// shortcut.
pub fn like_current(cx: &mut App) {
    let Some(now) = Now::own(cx) else {
        let playback = services(cx).playback.read(cx);
        let (title, why) = if playback.track().is_none() {
            (text::nothing_playing(), text::play_first())
        } else if playback.is_episode() {
            (text::cannot_thumb(), text::not_loaded_yet())
        } else {
            (text::cannot_like(), text::not_loaded_yet())
        };
        return reply(title.into(), None, why.into(), cx);
    };
    let track = super::Track::of(&now);
    let said = now::like(&now, cx);
    let (title, why) = match (said, now.track) {
        (Some(said), _) => (said, ""),
        (None, Track::Episode(episode)) => {
            // The request may have failed.
            let thumbs = services(cx).thumbs.clone();
            thumbs.update(cx, |thumbs, cx| thumbs.want(episode, cx));
            (text::cannot_thumb().into(), text::not_loaded_yet())
        }
        (None, _) => (text::cannot_like().into(), text::not_in_catalog()),
    };
    reply(title, Some(&track), why.into(), cx);
    let id = match now.track {
        Track::Episode(_) => Some(now.track),
        Track::Song(_) | Track::File(_) => now.song.map(Track::Song),
    };
    if let (Some(id), Some(liked)) = (id, now.is_liked(cx)) {
        expect_answer(Liked { id, liked, track }, cx);
    }
}

/// Remembers a like in case the service rejects it.
fn expect_answer(like: Liked, cx: &mut App) {
    let Some(notices) = notices(cx) else {
        return;
    };
    let mut sent = std::mem::take(&mut notices.sent);
    let services = services(cx);
    let (library, thumbs) = (services.library.read(cx), services.thumbs.read(cx));
    sent.retain(|it| {
        it.id != like.id
            && match it.id {
                Track::Song(song) => library.is_telling(song),
                Track::Episode(episode) => thumbs.is_telling(episode),
                Track::File(_) => false,
            }
    });
    sent.push(like);
    if let Some(notices) = self::notices(cx) {
        notices.sent = sent;
    }
}

fn like_refused(refused: &LikeRefused, cx: &mut App) {
    let Some(notices) = notices(cx) else {
        return;
    };
    // If the user has changed it back meanwhile, nothing is reverted.
    let is_it = |it: &Liked| it.id == refused.track && it.liked == refused.liked;
    if let Some(at) = notices.sent.iter().position(is_it) {
        let track = notices.sent.swap_remove(at).track;
        reply(refused.title.into(), Some(&track), refused.why.clone(), cx);
    }
}

/// Shows the result of a like, in place of the previous one.
fn reply(title: SharedString, track: Option<&super::Track>, note: SharedString, cx: &mut App) {
    if is_in_front(cx) {
        return;
    }
    let said = Said {
        about: Press::Liked,
        title,
        body: track.map(super::Track::line).unwrap_or_default(),
        note,
        buttons: Vec::new(),
        lasts: LIKED_LASTS,
    };
    let artwork = track.map_or(&Artwork::None, |track| &track.artwork);
    let replying = show(artwork, LIKED_COVER_TAKES, move |_| Some(said), cx);
    if let Some(notices) = notices(cx) {
        notices.replying = Some(replying);
    }
}

pub fn open_downloads(cx: &mut App) {
    super::show_main(cx);
    navigator::go(Route::Downloads, cx);
}

/// Shows a notification when all downloads are finished, not after each one.
fn watch_downloads(cx: &App) {
    let mut watch = services(cx).engine.downloads().watch();
    cx.spawn(async move |cx| {
        let mut done = Done::default();
        loop {
            cx.update(|cx| {
                let state = services(cx).engine.downloads().state();
                let Some(finished) = done.look(&state) else {
                    return;
                };
                let wanted = services(cx).settings.read(cx).system.notify_download;
                if wanted && !is_in_front(cx) {
                    say_done(finished, cx);
                }
            });
            if !watch.changed().await {
                return;
            }
        }
    })
    .detach();
}

/// Finished downloads that have not been announced yet.
#[derive(Default)]
struct Done {
    /// The highest ID so far. Newer downloads have higher ones. `None` until
    /// the existing downloads are loaded.
    last: Option<DownloadId>,
    fresh: Vec<Arc<Item>>,
}

impl Done {
    /// Returns all new downloads once none are pending.
    fn look(&mut self, state: &DownloadsState) -> Option<Vec<Arc<Item>>> {
        if !state.loaded {
            return None;
        }
        let files = state.files();
        let newest = files.iter().map(|file| file.id).max_by_key(|id| id.0);
        if let Some(last) = self.last {
            let fresh = files.iter().filter(|file| file.id.0 > last.0);
            let fresh = fresh.filter(|file| file.is_asked_for());
            self.fresh.extend(fresh.map(|file| file.item.clone()));
        }
        let last = self.last.map_or(0, |last| last.0);
        self.last = Some(DownloadId(newest.map_or(last, |newest| newest.0.max(last))));
        let goes_on = state.stopped.is_none()
            && !state.held
            && (state.jobs.iter()).any(|job| job.state.goes_on());
        (!goes_on && !self.fresh.is_empty()).then(|| std::mem::take(&mut self.fresh))
    }
}

fn say_done(finished: Vec<Arc<Item>>, cx: &mut App) {
    let episodes = finished
        .iter()
        .filter(|item| matches!(***item, Item::Episode(_)));
    let count = finished.len();
    let title = match episodes.count() {
        0 => text::downloaded_songs(count),
        all if all == count => text::downloaded_episodes(count),
        _ => text::downloaded_items(count),
    };
    let names = finished.iter().take(3).map(|item| &**item.title());
    let mut body = names.collect::<Vec<_>>().join(text::downloaded_separator());
    if count > 3 {
        body = text::downloaded_more(body);
    }
    cx.spawn(async move |cx| {
        let Some((toasts, _)) = toasts(cx).await else {
            return;
        };
        let shown = cx.background_executor().spawn(async move {
            toasts.show(&Toast {
                about: Press::Downloads,
                title: &title,
                body: &body,
                note: "",
                cover: None,
                buttons: &[],
                lasts: Duration::from_secs(24 * 60 * 60),
            })
        });
        if let Err(error) = shown.await {
            log::warn!("cannot show the download notification: {error}");
        }
    })
    .detach();
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use gpui::TestAppContext;
    use lapis_fixtures::Scene;
    use lapis_model::{EpisodeId, Origin};
    use lapis_player::queue::Source;

    use super::*;
    use crate::made_up::{self, World, until, until_told};

    const SONG: Track = Track::Song(SongId(100_000));

    #[derive(Clone, Debug, PartialEq)]
    struct Card {
        title: String,
        body: String,
        note: String,
        has_cover: bool,
    }

    /// Keeps the last notification of each kind, like the notification center.
    #[derive(Default)]
    struct Center(Mutex<HashMap<&'static str, Card>>);

    impl Notifier for Center {
        fn show(&self, toast: &Toast) -> windows::core::Result<()> {
            let card = Card {
                title: toast.title.into(),
                body: toast.body.into(),
                note: toast.note.into(),
                has_cover: toast.cover.is_some_and(Path::exists),
            };
            self.0.lock().unwrap().insert(toast.about.name(), card);
            Ok(())
        }
    }

    impl Center {
        fn card(&self, about: Press) -> Option<Card> {
            self.0.lock().unwrap().get(about.name()).cloned()
        }
    }

    struct Room {
        center: Arc<Center>,
        world: World,
    }

    impl Room {
        fn new(scene: Scene, cx: &mut TestAppContext) -> Self {
            let world = made_up::start_in(scene, cx);
            let center = Arc::<Center>::default();
            cx.update(|cx| {
                start(cx);
                cx.global_mut::<Notices>().toasts = Some(center.clone());
                let folder = services(cx).engine.dir().join("notices");
                std::fs::create_dir_all(folder).unwrap();
            });
            Self { center, world }
        }

        fn play(track: Track, cx: &mut TestAppContext) {
            let source = Source {
                origin: Origin::Other,
                name: "list".into(),
                scene: lapis_model::Scene::Elsewhere,
            };
            let playback = cx.read(|cx| services(cx).playback.clone());
            playback.update(cx, |playback, cx| {
                playback.play_list(vec![track.into()], Some(0), source, cx);
            });
            until(cx, "the track", |cx| {
                Now::own(cx).is_some_and(|now| now.track == track)
            });
        }

        #[track_caller]
        fn comes(&self, title: &str, cx: &mut TestAppContext) -> Card {
            let card = || self.center.card(Press::Liked);
            until(cx, title, |_| card().is_some_and(|it| it.title == title));
            card().unwrap()
        }
    }

    fn line(cx: &TestAppContext) -> String {
        cx.read(|cx| super::super::Track::of(&Now::get(cx).unwrap()).line())
    }

    /// Whether the current song is liked. No song is until the liked songs are
    /// loaded.
    fn is_liked(cx: &mut TestAppContext) -> bool {
        until(cx, "the liked songs", |cx| {
            services(cx).library.read(cx).liked().next().is_some()
        });
        cx.read(|cx| Now::get(cx).unwrap().is_liked(cx).unwrap())
    }

    #[gpui::test]
    fn each_press_replaces_the_last_result(cx: &mut TestAppContext) {
        let room = Room::new(Scene::Usual, cx);
        Room::play(SONG, cx);
        let liked = is_liked(cx);
        for liked in [!liked, liked] {
            cx.update(like_current);
            let card = room.comes(crate::things::song_actions::liked_words(liked), cx);
            assert_eq!(card.body, line(cx));
            assert!(card.has_cover);
        }
        assert_eq!(room.center.0.lock().unwrap().len(), 1);
    }

    #[gpui::test]
    fn a_refused_like_is_corrected(cx: &mut TestAppContext) {
        let room = Room::new(Scene::Usual, cx);
        for track in [SONG, Track::Episode(EpisodeId(10_127))] {
            Room::play(track, cx);
            let is_liked = |cx: &App| Now::get(cx).unwrap().is_liked(cx);
            until(cx, "the like state", |cx| {
                let is_loaded = services(cx).library.read(cx).liked().next().is_some();
                is_loaded && is_liked(cx).is_some()
            });
            let before = cx.read(is_liked);
            room.world.backend.set_scene(Scene::Offline);
            cx.update(like_current);
            until(cx, "the correction", |_| {
                let card = room.center.card(Press::Liked);
                card.is_some_and(|card| card.note == common::network_lost())
            });
            assert_eq!(cx.read(is_liked), before);
            let card = room.center.card(Press::Liked).unwrap();
            assert_eq!(card.body, line(cx));
            assert!(card.title.ends_with("失败"));
            room.center.0.lock().unwrap().clear();
            room.world.backend.set_scene(Scene::Usual);
        }
    }

    #[gpui::test]
    fn a_like_taken_back_in_time_is_not_reported_as_failed(cx: &mut TestAppContext) {
        let room = Room::new(Scene::Usual, cx);
        Room::play(SONG, cx);
        let liked = is_liked(cx);
        room.world.backend.set_scene(Scene::Offline);
        cx.update(like_current);
        cx.update(like_current);
        until(cx, "the answer", |cx| {
            !services(cx).library.read(cx).is_telling(SongId(100_000))
        });
        cx.run_until_parked();
        let card = room.comes(crate::things::song_actions::liked_words(liked), cx);
        assert_eq!(card.note, "");
    }

    #[gpui::test]
    fn the_reason_is_shown_if_nothing_can_be_liked(cx: &mut TestAppContext) {
        let room = Room::new(Scene::SignedOut, cx);
        cx.update(like_current);
        assert_eq!(room.comes(text::nothing_playing(), cx).body, "");

        Room::play(SONG, cx);
        cx.update(like_current);
        let why = cx.read(|cx| {
            use crate::shell::account::{Act, locked};
            locked(Act::Like, cx).unwrap()
        });
        assert_eq!(room.comes(&why, cx).body, line(cx));

        // Two minutes of silence without tags. Short sounds are left out.
        const BYTES: u32 = 4_000_000;
        let mut wave = b"RIFF".to_vec();
        wave.extend((BYTES + 36).to_le_bytes());
        wave.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
        wave.extend(8_000_u32.to_le_bytes());
        wave.extend((8_000_u32 * 4).to_le_bytes());
        wave.extend(b"\x04\0\x10\0data");
        wave.extend(BYTES.to_le_bytes());
        wave.resize(wave.len() + BYTES as usize, 0);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.wav"), wave).unwrap();
        let engine = cx.update(|cx| services(cx).engine.weak().upgrade().unwrap());
        drop(engine.local().add_folder(dir.path()));
        until_told(cx, "the file", engine.local().watch(), || {
            !engine.local().state().songs.all().is_empty()
        });
        let file = engine.local().state().songs.all()[0].id;
        drop(engine);
        Room::play(Track::File(file), cx);
        cx.update(like_current);
        let card = room.comes(text::cannot_like(), cx);
        assert_eq!(card.note, text::not_in_catalog());
        assert_eq!(card.body, line(cx));
    }

    #[gpui::test]
    fn the_like_button_tells_which_song_it_was_for(cx: &mut TestAppContext) {
        let room = Room::new(Scene::Usual, cx);
        Room::play(SONG, cx);
        let (first, liked) = (line(cx), is_liked(cx));
        cx.update(announce);
        until(cx, "the song notification", |_| {
            room.center.card(Press::Song).is_some()
        });
        Room::play(Track::Song(SongId(100_321)), cx);
        cx.update(like);
        let card = room.comes(crate::things::song_actions::liked_words(!liked), cx);
        assert_eq!(card.body, first);
        assert_eq!(room.center.0.lock().unwrap().len(), 2);
    }
}
