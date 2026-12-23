//! Says, while the main window is not in front, what plays now and what has
//! been downloaded.

use std::{
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use async_channel::Sender;
use gpui::{App, AppContext as _, AsyncApp, Task};
use lapis_files::{DownloadId, DownloadsState, Item};
use lapis_model::Track;
use lapis_ui::{LogoPaint, LogoPicture};

use super::{
    Desktop, Event, Shown,
    toast::{self, Press, Toast, Toasts},
};
use crate::app::looks;
use crate::data::artwork;
use crate::playing::now::Now;
use crate::services::services;
use crate::shell::{navigator, route::Route};
use crate::text::{common, desktop as text};

/// One name for all that the system keeps for lapis. A development build must
/// not write over what an installed one has told it.
pub const APP_ID: &str = if cfg!(feature = "devtools") {
    "FYWinds.Lapis.Dev"
} else {
    "FYWinds.Lapis"
};

/// A song is announced without its cover rather than when it is half over.
const COVER_TAKES: Duration = Duration::from_secs(3);

type Like = Rc<dyn Fn(&mut App)>;

#[derive(Default)]
pub struct Notices {
    /// From the first notice on.
    toasts: Option<Arc<Toasts>>,
    /// The logo the system has for them, or gets at the moment.
    logo: Option<LogoPaint>,
    is_logo_coming: bool,
    /// The last one there was.
    track: Option<Track>,
    /// It is another one than before, and has not begun to play.
    is_new: bool,
    /// Two files take turns: the system may still be reading the last one.
    covers: usize,
    /// Likes what the notice is about, whatever plays when it is pressed.
    like: Option<Like>,
    announcing: Option<Task<()>>,
}

fn notices(cx: &mut App) -> Option<&mut Notices> {
    let running = cx.global_mut::<Desktop>().running.as_mut();
    running.map(|running| &mut running.notices)
}

fn is_in_front(cx: &App) -> bool {
    cx.global::<Desktop>().handle.is_in_front()
}

/// Something about what plays has changed.
pub fn follow(shown: &Shown, cx: &mut App) {
    let Some(now) = &shown.now else {
        return;
    };
    let Some(notices) = notices(cx) else {
        return;
    };
    if notices.track != Some(now.track) {
        // What was left open the last time is not news.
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
    let file = artwork::file(&now.artwork, 300, cx);
    let background = cx.background_executor().clone();
    let announcing = cx.spawn(async move |cx| {
        let picture = background.spawn(async move { artwork::square_jpeg(&file.await.ok()?) });
        let late = background.timer(COVER_TAKES);
        let picture = futures_lite::future::or(picture, async {
            late.await;
            None
        });
        let picture = picture.await;
        let Some((toasts, folder)) = toasts(cx).await else {
            return;
        };
        let cover = picture.and_then(|picture| {
            let number = cx.update(|cx| {
                let notices = notices(cx)?;
                notices.covers += 1;
                Some(notices.covers % 2)
            })?;
            Some((folder.join(format!("cover-{number}.jpg")), picture))
        });
        // Whether it is liked may have become known only now.
        let Some(said) = cx.update(|cx| Said::about(&now, cx)) else {
            return;
        };
        let shown = background.spawn(async move {
            let cover = cover.and_then(|(path, picture)| {
                let written = std::fs::write(&path, picture);
                written.is_ok().then_some(path)
            });
            toasts.show(&said.toast(cover.as_deref()))
        });
        if let Err(error) = shown.await {
            log::warn!("the system does not announce the song: {error}");
        }
    });
    if let Some(notices) = notices(cx) {
        notices.announcing = Some(announcing);
    }
}

struct Said {
    title: String,
    body: String,
    buttons: Vec<(&'static str, Press)>,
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
        let like = now.song.zip(liked).map(|(song, liked)| {
            Rc::new(move |cx: &mut App| {
                let library = services(cx).library.clone();
                library.update(cx, |library, cx| library.set_liked(song, !liked, cx));
            }) as Like
        });
        notices(cx)?.like = like;
        Some(Self {
            title: now.title.text().to_string(),
            body,
            buttons,
        })
    }

    fn toast<'a>(&'a self, cover: Option<&'a Path>) -> Toast<'a> {
        Toast {
            about: Press::Song,
            title: &self.title,
            body: &self.body,
            cover,
            buttons: &self.buttons,
            lasts: Duration::from_secs(300),
        }
    }
}

/// The way to say something, and where the pictures for it go. `None` where
/// the system has none.
async fn toasts(cx: &mut AsyncApp) -> Option<(Arc<Toasts>, PathBuf)> {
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
        Ok(toasts) => Arc::new(toasts),
        Err(error) => {
            log::warn!("there are no notifications: {error}");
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
    // Nothing is left that was said with one of those.
    for file in std::fs::read_dir(folder)?.flatten() {
        if file.file_name().to_string_lossy().starts_with(LOGO) {
            _ = std::fs::remove_file(file.path());
        }
    }
    introduce(folder, paint)?;
    Toasts::new(APP_ID, events)
}

/// How the files with the logo begin.
const LOGO: &str = "icon";

/// Tells the system what lapis looks like. Every logo has a file of its own:
/// what is already said may still be shown with another.
fn introduce(folder: &Path, paint: LogoPaint) -> windows::core::Result<()> {
    let LogoPaint { mark, ground, .. } = paint;
    let name = format!("{LOGO}-{mark:?}-{ground:06x}.png");
    // The system only finds it by a path as it would write it itself.
    let path = std::path::absolute(folder.join(name))?;
    match LogoPicture::new(paint, 256) {
        Some(picture) => std::fs::write(&path, picture.png())?,
        None => std::fs::write(&path, include_bytes!("../../assets/lapis.png"))?,
    }
    toast::introduce(APP_ID, &path)
}

/// Has the notices come with the logo as it is now.
pub fn show_logo(cx: &mut App) {
    let paint = looks::logo(cx);
    let folder = services(cx).engine.dir().join("notices");
    let Some(notices) = notices(cx) else {
        return;
    };
    // Before the first of them the system need not know.
    if notices.toasts.is_none() || notices.is_logo_coming || notices.logo == Some(paint) {
        return;
    }
    notices.logo = Some(paint);
    notices.is_logo_coming = true;
    let told = cx.background_spawn(async move { introduce(&folder, paint) });
    cx.spawn(async move |cx| {
        if let Err(error) = told.await {
            log::warn!("the notifications keep the logo they have: {error}");
        }
        cx.update(|cx| {
            if let Some(notices) = self::notices(cx) {
                notices.is_logo_coming = false;
            }
            // It may be another one again.
            show_logo(cx);
        });
    })
    .detach();
}

/// Call for what was pressed on a notice, besides what is on the taskbar too.
pub fn like(cx: &mut App) {
    // It is done once, as the button says.
    if let Some(like) = notices(cx).and_then(|notices| notices.like.take()) {
        like(cx);
    }
}

pub fn open_downloads(cx: &mut App) {
    super::show_main(cx);
    navigator::go(Route::Downloads, cx);
}

/// Says when nothing is left to download, not after each of a hundred songs.
pub fn watch_downloads(cx: &App) {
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

/// What has been downloaded and not been spoken of.
#[derive(Default)]
struct Done {
    /// Later ones have higher numbers. `None` until the old ones are known.
    last: Option<DownloadId>,
    fresh: Vec<Arc<Item>>,
}

impl Done {
    /// All of it, once nothing more is to come.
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
                cover: None,
                buttons: &[],
                lasts: Duration::from_secs(24 * 60 * 60),
            })
        });
        if let Err(error) = shown.await {
            log::warn!("the system does not say what was downloaded: {error}");
        }
    })
    .detach();
}
