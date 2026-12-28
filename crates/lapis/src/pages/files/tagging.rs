//! Adds missing tags to downloaded files. This is only started by the user. It
//! continues when the dialog is closed.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use async_channel::{Receiver, Sender};
use futures_lite::future;
use gpui::{App, AppContext as _, AsyncApp, Context, Entity, Global, SharedString, Task};
use lapis_files::{DownloadId, Downloaded, Extra, ExtraTags, Failure, FailureKind, Item, Untagged};
use lapis_model::{AlbumId, Answer, ArtistRef, Backend, Error, ErrorKind, Lyrics, Song, SongId};
use lapis_store::{CacheKey, Profile};
use lapis_ui::{IconName, Toast, toast};
use serde::de::DeserializeOwned;

use super::dialogs;
use super::shelf::shelf;
use super::upgrade::LOT;
use crate::services::services;
use crate::text::{common, files_downloads, files_tags as text};
use crate::words;

/// Pause after each request for a single song or album.
const PACE: Duration = Duration::from_millis(300);
/// The work ends after this many failed requests in a row, because the service may
/// be refusing all of them.
const PATIENCE: usize = 3;
/// How long it is remembered that the service does not have something. It may be
/// added later.
const MISSING: Duration = Duration::from_hours(30 * 24);

#[derive(Clone, Default)]
pub struct Report {
    /// Number of files that got new tags.
    pub changed: usize,
    /// Number of files without anything to add.
    pub complete: usize,
    /// The titles of the files that lack tags because of an error, and the error.
    pub failed: Vec<(SharedString, SharedString)>,
    /// Number of files that were not looked at.
    pub left: usize,
    /// The message if it ended early. `None` if the user stopped it.
    pub trouble: Option<SharedString>,
}

#[derive(Clone)]
pub enum State {
    /// The user has not decided yet.
    Asks(Vec<Arc<Downloaded>>),
    Runs {
        done: usize,
        all: usize,
        is_stopping: bool,
    },
    Done(Report),
}

pub struct Tagging {
    state: State,
    /// Dropped to stop the work.
    stop: Option<Sender<()>>,
    working: Task<()>,
}

struct Installed(Entity<Tagging>);

impl Global for Installed {}

pub fn tagging(cx: &mut App) -> Entity<Tagging> {
    if let Some(Installed(tagging)) = cx.try_global() {
        return tagging.clone();
    }
    let tagging = cx.new(|_| Tagging {
        state: State::Asks(Vec::new()),
        stop: None,
        working: Task::ready(()),
    });
    cx.set_global(Installed(tagging.clone()));
    tagging
}

/// Asks whether to add missing tags to these files. If this is already running,
/// shows its progress instead.
pub fn ask(files: Vec<Arc<Downloaded>>, cx: &mut App) {
    tagging(cx).update(cx, |this, cx| {
        if !matches!(this.state, State::Runs { .. }) {
            this.state = State::Asks(files);
            cx.notify();
        }
    });
    dialogs::tag(cx);
}

/// Like [`ask`], for all downloaded files.
pub fn ask_for_all(cx: &mut App) {
    let state = shelf(cx).read(cx).downloads().clone();
    let files = state.files().iter().filter(|file| file.takes_tags());
    ask(files.cloned().collect(), cx);
}

/// Shows the result if the dialog was closed in the meantime.
fn tell(report: &Report, cx: &mut App) {
    if dialogs::is_tagging(cx) {
        return;
    }
    let said = if report.trouble.is_some() {
        text::done_stopped().to_owned()
    } else if report.changed > 0 || report.failed.is_empty() {
        headline(report)
    } else {
        text::done_failed(report.failed.len())
    };
    let said = Toast::new(said).icon(IconName::Tag);
    toast(cx, said.action(common::see(), |_, cx| dialogs::tag(cx)));
}

pub fn headline(report: &Report) -> String {
    match report.changed {
        0 => text::done_none().to_owned(),
        count => text::done(count),
    }
}

impl Tagging {
    pub fn state(&self) -> &State {
        &self.state
    }

    pub fn start(&mut self, cx: &mut Context<Self>) {
        let State::Asks(files) = &mut self.state else {
            return;
        };
        let files = std::mem::take(files);
        let (stop, stopped) = async_channel::bounded(1);
        self.stop = Some(stop);
        self.state = State::Runs {
            done: 0,
            all: files.len(),
            is_stopping: false,
        };
        self.working = cx.spawn(async move |this, cx| {
            let tell_done = |now: usize, cx: &mut AsyncApp| {
                let _ = this.update(cx, |this, cx| {
                    if let State::Runs { done, .. } = &mut this.state {
                        *done = now;
                        cx.notify();
                    }
                });
            };
            let report = run(files, &stopped, tell_done, cx).await;
            let _ = this.update(cx, |this, cx| {
                this.stop = None;
                this.state = State::Done(report.clone());
                cx.notify();
            });
            cx.update(|cx| tell(&report, cx));
        });
        cx.notify();
    }

    /// The file being written is still finished.
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        self.stop = None;
        if let State::Runs { is_stopping, .. } = &mut self.state {
            *is_stopping = true;
        }
        cx.notify();
    }
}

/// Why the remaining files are not looked at.
enum End {
    Stopped,
    /// Contains the whole message.
    Trouble(SharedString),
}

impl End {
    fn by(why: impl ToString) -> Self {
        Self::Trouble(text::done_stopped_by(why.to_string()).into())
    }
}

/// Why the values for a file could not be collected.
enum Trouble {
    /// Other files may still work.
    File(SharedString),
    All(End),
}

impl From<End> for Trouble {
    fn from(end: End) -> Self {
        Self::All(end)
    }
}

/// Waits for something, unless the user stops everything before.
async fn or_stop<T>(work: impl Future<Output = T>, stopped: &Receiver<()>) -> Result<T, End> {
    let stop = async {
        // Nothing is ever sent.
        let _ = stopped.recv().await;
        Err(End::Stopped)
    };
    future::or(stop, async { Ok(work.await) }).await
}

/// Whether all other requests would fail as well.
fn stops_all(error: &Error) -> bool {
    matches!(
        error.kind,
        ErrorKind::Offline
            | ErrorKind::SignedOut
            | ErrorKind::Verification
            | ErrorKind::PhoneNeeded
            | ErrorKind::Limit
            | ErrorKind::Closed
    )
}

fn why(failure: &Failure) -> SharedString {
    match failure.kind {
        FailureKind::InUse => text::in_use(),
        FailureKind::Damaged => text::damaged(),
        FailureKind::NoFolder => common::file_gone(),
        FailureKind::NoPermission => files_downloads::no_permission(),
        FailureKind::DiskFull => files_downloads::disk_full(),
        _ => files_downloads::disk_trouble(),
    }
    .into()
}

async fn run(
    files: Vec<Arc<Downloaded>>,
    stopped: &Receiver<()>,
    tell: impl Fn(usize, &mut AsyncApp),
    cx: &mut AsyncApp,
) -> Report {
    let mut report = Report::default();
    let ended = work(&files, &mut report, stopped, tell, cx).await;
    let looked_at = report.changed + report.complete + report.failed.len();
    report.left = files.len() - looked_at;
    if let Err(End::Trouble(why)) = ended {
        report.trouble = Some(why);
    }
    report
}

async fn work(
    files: &[Arc<Downloaded>],
    report: &mut Report,
    stopped: &Receiver<()>,
    tell: impl Fn(usize, &mut AsyncApp),
    cx: &mut AsyncApp,
) -> Result<(), End> {
    let ids: Vec<DownloadId> = files.iter().map(|file| file.id).collect();
    let untagged = cx.update(|cx| services(cx).engine.downloads().untagged(ids));
    let untagged = or_stop(untagged, stopped).await?;
    let untagged = untagged.map_err(|error| End::by(words::trouble(&error)))?;
    report.complete = files.len() - untagged.len();

    let files: HashMap<DownloadId, &Arc<Downloaded>> =
        files.iter().map(|file| (file.id, file)).collect();
    let mut open = Vec::with_capacity(untagged.len());
    for (id, untagged) in untagged {
        match (files.get(&id), untagged) {
            (Some(file), Ok(untagged)) => open.push((*file, untagged)),
            (Some(file), Err(failure)) => {
                let title = file.item.title().clone();
                report.failed.push((title.into(), why(&failure)));
            }
            (None, _) => {}
        }
    }
    let mut done = report.complete + report.failed.len();
    tell(done, cx);

    let mut sources = Sources {
        profile: cx.update(|cx| services(cx).engine.profile()),
        songs: HashMap::new(),
        unknown: HashMap::new(),
        albums: HashMap::new(),
        stopped,
        failures: 0,
    };
    let songs = open.iter().filter_map(|(file, untagged)| {
        let song = song_of(file)?;
        // Files of the official client do not contain the date.
        let is_unknown = song.released_at.is_none();
        let has_gap = [Extra::Date, Extra::Disc].iter();
        let has_gap = has_gap.into_iter().any(|it| untagged.missing.contains(it));
        (is_unknown && has_gap).then_some(song.id)
    });
    sources.load_songs(songs.collect(), cx).await?;

    for (file, untagged) in open {
        let Some(song) = song_of(file) else {
            continue;
        };
        let failed = match sources.tags(file, song, &untagged, cx).await {
            Ok(tags) => {
                let id = file.id;
                let answer = cx.update(|cx| services(cx).engine.downloads().add_tags(id, tags));
                // Not interrupted, so that the result is known.
                match answer.await {
                    Ok(Ok(true)) => {
                        report.changed += 1;
                        None
                    }
                    Ok(Ok(false)) => {
                        report.complete += 1;
                        None
                    }
                    Ok(Err(failure)) if failure.kind == FailureKind::DiskFull => {
                        return Err(End::by(why(&failure)));
                    }
                    Ok(Err(failure)) => {
                        log::warn!("tags could not be added: {}", failure.detail);
                        Some(why(&failure))
                    }
                    Err(error) => return Err(End::by(words::trouble(&error))),
                }
            }
            // The file is not changed, so that it is written only once, when
            // everything is known.
            Err(Trouble::File(why)) => Some(why),
            Err(Trouble::All(end)) => return Err(end),
        };
        if let Some(why) = failed {
            report.failed.push((file.item.title().clone().into(), why));
        }
        done += 1;
        tell(done, cx);
    }
    Ok(())
}

fn song_of(file: &Downloaded) -> Option<&Song> {
    match &*file.item {
        Item::Song(song) => Some(song),
        Item::Cloud(file) => Some(&file.song),
        Item::Episode(_) => None,
    }
}

/// Where the values of the tags come from: what is on disk already, or else the
/// service. Its answers are cached, also that it does not have something, so that
/// files that cannot be completed do not cause requests every time.
struct Sources<'a> {
    profile: Profile,
    songs: HashMap<SongId, Song>,
    /// Songs that could not be loaded, and why.
    unknown: HashMap<SongId, SharedString>,
    /// The artists of albums. `None` if the album no longer exists.
    albums: HashMap<AlbumId, Option<Arc<[ArtistRef]>>>,
    stopped: &'a Receiver<()>,
    /// Number of requests that failed since the last successful one.
    failures: usize,
}

impl Sources<'_> {
    /// Sends a request. The answer is `None` if the item does not exist.
    async fn ask<T: 'static>(
        &mut self,
        ask: impl FnOnce(&Arc<dyn Backend>) -> Answer<T>,
        cx: &mut AsyncApp,
    ) -> Result<Option<T>, Trouble> {
        let answer = cx.update(|cx| services(cx).ask(ask));
        let answer = or_stop(answer, self.stopped).await?;
        or_stop(cx.background_executor().timer(PACE), self.stopped).await?;
        match answer {
            Err(error) if stops_all(&error) => Err(End::by(words::trouble(&error)).into()),
            Err(error) if !error.is_gone() => {
                log::warn!("a value for the tags could not be loaded: {error}");
                self.failures += 1;
                let why = words::trouble(&error);
                Err(match self.failures {
                    PATIENCE => End::Trouble(text::done_gave_up(why).into()).into(),
                    _ => Trouble::File(text::not_loaded(why).into()),
                })
            }
            answer => {
                self.failures = 0;
                Ok(answer.ok())
            }
        }
    }

    /// Returns a value from the cache. `None` if the service has to be asked,
    /// `Some(None)` if it does not have the value.
    async fn cached<T: DeserializeOwned + Send + 'static>(
        &self,
        key: CacheKey<Option<T>>,
    ) -> Option<Option<T>> {
        let known = self.profile.cached(key).await.ok()??;
        (known.value.is_some() || known.is_within(MISSING)).then_some(known.value)
    }

    async fn load_songs(&mut self, ids: Vec<SongId>, cx: &mut AsyncApp) -> Result<(), End> {
        if ids.is_empty() {
            return Ok(());
        }
        let known = self.profile.cached_songs(ids.clone()).await;
        let known = known.unwrap_or_default().into_iter();
        self.songs.extend(known.map(|it| (it.value.id, it.value)));
        let mut open = Vec::new();
        for id in ids {
            if self.is_dated(id) {
                continue;
            }
            let asked = self.profile.cached(CacheKey::no_release_date(id)).await;
            let asked = asked.ok().flatten();
            if !asked.is_some_and(|asked| asked.is_within(MISSING)) {
                open.push(id);
            }
        }
        for lot in open.chunks(LOT) {
            let ids = lot.to_vec();
            match self.ask(|it| it.songs(ids), cx).await {
                Ok(songs) => {
                    let songs = songs.unwrap_or_default();
                    drop(self.profile.cache_songs(songs.clone()));
                    self.songs
                        .extend(songs.into_iter().map(|song| (song.id, song)));
                    for id in lot.iter().filter(|id| !self.is_dated(**id)) {
                        drop(self.profile.cache(CacheKey::no_release_date(*id), ()));
                    }
                }
                Err(Trouble::File(why)) => {
                    self.unknown.extend(lot.iter().map(|id| (*id, why.clone())));
                }
                Err(Trouble::All(end)) => return Err(end),
            }
        }
        Ok(())
    }

    fn is_dated(&self, id: SongId) -> bool {
        let song = self.songs.get(&id);
        song.is_some_and(|song| song.released_at.is_some())
    }

    async fn album_artists(
        &mut self,
        id: AlbumId,
        cx: &mut AsyncApp,
    ) -> Result<Option<Arc<[ArtistRef]>>, Trouble> {
        if let Some(artists) = self.albums.get(&id) {
            return Ok(artists.clone());
        }
        let artists = match self.cached(CacheKey::album_artists(id)).await {
            Some(artists) => artists,
            None => {
                let page = self.profile.cached(CacheKey::album(id)).await;
                let album = match page.ok().flatten() {
                    Some(page) => Some(page.value),
                    None => self.ask(|it| it.album(id), cx).await?,
                };
                let artists = album.map(|album| album.summary.artists);
                let key = CacheKey::album_artists(id);
                drop(self.profile.cache(key, artists.clone()));
                artists
            }
        };
        self.albums.insert(id, artists.clone());
        Ok(artists)
    }

    async fn add_lyrics(
        &mut self,
        song: SongId,
        saved: Option<&str>,
        tags: &mut ExtraTags,
        cx: &mut AsyncApp,
    ) -> Result<(), Trouble> {
        if let Some(text) = saved {
            tags.set_lyric_text(text);
            return Ok(());
        }
        let text = match self.cached(CacheKey::lyric_text(song)).await {
            Some(text) => text,
            None => {
                let shown = self.profile.cached(CacheKey::lyrics(song)).await;
                let shown = shown.ok().flatten().map(|shown| shown.value);
                if let Some(Lyrics::Written(sheet)) = shown {
                    tags.set_lyrics(&sheet);
                    return Ok(());
                }
                let text = self.ask(|it| it.lyric_text(song), cx).await?.flatten();
                let key = CacheKey::lyric_text(song);
                drop(self.profile.cache(key, text.clone()));
                text
            }
        };
        if let Some(text) = text {
            tags.set_lyric_text(&text);
        }
        Ok(())
    }

    /// Collects the values for the tags that a file does not have.
    async fn tags(
        &mut self,
        file: &Arc<Downloaded>,
        noted: &Song,
        untagged: &Untagged,
        cx: &mut AsyncApp,
    ) -> Result<ExtraTags, Trouble> {
        if let Some(why) = self.unknown.get(&noted.id) {
            return Err(Trouble::File(why.clone()));
        }
        let song = self.songs.get(&noted.id).unwrap_or(noted).clone();
        let mut tags = ExtraTags::default();
        tags.set_song(&song);
        if untagged.missing.contains(&Extra::AlbumArtist)
            && let Some(id) = song.album.id
            && let Some(artists) = self.album_artists(id, cx).await?
        {
            tags.set_album_artists(&artists);
        }
        if untagged.needs_lyrics() {
            let saved = untagged.lyrics.as_deref();
            self.add_lyrics(song.id, saved, &mut tags, cx).await?;
        }
        if untagged.missing.contains(&Extra::Gain) {
            let loudness = cx.update(|cx| services(cx).engine.loudness_of(file));
            if let Some((gain, peak)) = or_stop(loudness, self.stopped).await? {
                tags.set_loudness(gain, peak);
            }
        }
        Ok(tags)
    }
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use std::thread;

    use gpui::TestAppContext;
    use lapis_fixtures::{Scene, Verses};
    use lapis_model::{CloudFile, Quality};

    use super::*;
    use crate::made_up;

    /// Adds tags to all files and returns the result.
    #[track_caller]
    fn tag_all(cx: &mut TestAppContext) -> Report {
        cx.update(|cx| {
            ask_for_all(cx);
            tagging(cx).update(cx, |this, cx| this.start(cx));
        });
        for _ in 0..4000 {
            cx.executor().advance_clock(PACE);
            cx.run_until_parked();
            if let State::Done(report) = cx.update(|cx| tagging(cx).read(cx).state().clone()) {
                return report;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!("the work did not end");
    }

    #[gpui::test]
    fn files_get_what_they_lack(cx: &mut TestAppContext) {
        let world = made_up::start(cx);
        // The service has lyrics for two of them.
        let has_lyrics = |song: &Song| {
            let lyrics = Verses::default().lyrics(song.id);
            matches!(lyrics, Some(Ok(Lyrics::Written(_))))
        };
        let songs = lapis_fixtures::picks(SongId(100_321), 60).songs;
        let (with, without): (Vec<_>, Vec<_>) = songs.into_iter().partition(has_lyrics);
        let songs = with.into_iter().take(2);
        let songs = songs.chain(without.into_iter().take(2));
        // Cloud files are downloaded without additional tags. A small size, because
        // the mock service sends slowly.
        let items = songs.enumerate().map(|(at, song)| {
            Item::Cloud(CloudFile {
                song,
                // One of them is not in the catalog.
                matched: at > 0,
                name: "a.mp3".into(),
                size: 50_000,
                bitrate: 320_000,
                added_at: None,
            })
        });
        let items = items.collect();
        cx.update(|cx| {
            let downloads = services(cx).engine.downloads();
            drop(downloads.add(items, Quality::Standard));
        });
        made_up::until(cx, "the files", |cx| {
            services(cx).engine.downloads().state().files().len() == 4
        });
        cx.update(shelf);
        cx.run_until_parked();

        // Without a connection, nothing is changed.
        world.backend.set_scene(Scene::Offline);
        let report = tag_all(cx);
        assert_eq!((report.changed, report.left), (0, 3));
        assert!(report.trouble.is_some());

        // The service refuses every request, so it is not asked over and over. No
        // file is changed, although some of the tags are known.
        world.backend.set_scene(Scene::Error);
        let report = tag_all(cx);
        assert_eq!((report.changed, report.complete), (0, 0));
        assert_eq!((report.failed.len(), report.left), (2, 1));
        assert!(report.trouble.is_some());

        world.backend.set_scene(Scene::Usual);
        let report = tag_all(cx);
        assert_eq!((report.changed, report.left), (3, 0));
        assert!(report.failed.is_empty() && report.trouble.is_none());
        let artists = cx.read(|cx| {
            let state = services(cx).engine.downloads().state();
            let files = state.files().iter().filter(|file| file.takes_tags());
            let artist = |file: &Arc<Downloaded>| {
                let info = lapis_files::read(&file.path).expect("the file can be read");
                info.tags.album_artist
            };
            files.map(artist).collect::<Vec<_>>()
        });
        assert!(artists.iter().all(|artist| !artist.is_empty()));

        // Files without lyrics are not asked about again.
        world.backend.set_scene(Scene::Offline);
        let report = tag_all(cx);
        assert_eq!((report.changed, report.complete), (0, 3));
        assert!(report.trouble.is_none());
    }
}
