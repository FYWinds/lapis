//! Downloads playlists to disk ahead of time, so that they open at once on a
//! slow network and are available offline. Also checks from time to time which
//! songs of the account's own playlists can still be played.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::RangeInclusive;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{App, AsyncApp, Context, Task};
use lapis_model::{
    Error, ErrorKind, Phase, PlayState, Playlist, PlaylistId, PlaylistKind, Result, SongId,
    TrackEntry,
};
use lapis_store::{Pin, Profile};

use crate::data::availability;
use crate::data::library::LibraryEvent;
use crate::services::services;

/// How many songs to request at once.
const LOTS: RangeInclusive<f32> = 60.0..=500.0;
/// Target duration of one request. Songs that have arrived are kept even if a
/// later request fails.
const TAKES: Duration = Duration::from_secs(3);
/// A page that opens requests what is on screen first.
const SETTLED: Duration = Duration::from_secs(2);
/// Delay after startup, which already has enough to load.
const START: Duration = Duration::from_secs(30);
/// Interval between checks for changed playlists.
const ROUND: Duration = Duration::from_secs(20 * 60);
/// Pause between two playlists.
const REST: Duration = Duration::from_secs(3);
/// If requests take longer than this on average, the network is too slow for
/// background downloads.
const SLOW: Duration = Duration::from_secs(6);
/// How many songs to check at once: as many as fit into one request.
const CHECKED: usize = 500;
/// How long a cached playlist stays valid if its last change is unknown.
const GOOD: Duration = Duration::from_secs(24 * 60 * 60);

/// Loads the missing and outdated songs of a playlist that is being shown.
/// Dropping the task stops it.
pub fn complete<P: 'static>(playlist: &Playlist, cx: &mut Context<P>) -> Task<()> {
    let entries = playlist.entries.clone();
    cx.spawn(async move |_, cx| {
        cx.background_executor().timer(SETTLED).await;
        let mut rest = &entries[..];
        let mut lot = Lot::new();
        while !rest.is_empty() && has_room(false, cx).await {
            let ids = lot.take(&mut rest);
            let (count, since) = (ids.len(), Instant::now());
            let asked = cx.update(|cx| {
                let songs = services(cx).songs.clone();
                songs.update(cx, |songs, cx| songs.fetch(ids, cx))
            });
            asked.await;
            lot.took(count, since.elapsed());
        }
    })
}

/// Waits until nothing else needs the connection. Returns false when offline.
pub async fn has_room(after_pages: bool, cx: &mut AsyncApp) -> bool {
    loop {
        let has_room = cx.update(|cx| {
            let services = services(cx);
            if services.network.read(cx).is_offline() {
                return None;
            }
            let waits = after_pages && services.songs.read(cx).is_asking();
            Some(!waits && !is_hungry(cx))
        });
        match has_room {
            Some(false) => cx.background_executor().timer(REST).await,
            answer => return answer.is_some(),
        }
    }
}

/// Whether the current track is still loading and may need all the bandwidth.
fn is_hungry(cx: &App) -> bool {
    let engine = &services(cx).engine;
    let position = engine.player().position();
    match services(cx).playback.read(cx).snapshot().state {
        PlayState::Loading => true,
        PlayState::Playing => {
            let end = position.length.unwrap_or_default();
            position.buffered.end + Duration::from_secs(1) < end
        }
        _ => false,
    }
}

/// How many songs to request next.
struct Lot(f32);

impl Lot {
    fn new() -> Self {
        Self(*LOTS.start())
    }

    /// Splits the next batch off the front of `rest`.
    fn take(&self, rest: &mut &[TrackEntry]) -> Vec<SongId> {
        let (lot, left) = rest.split_at(rest.len().min(self.0 as usize));
        *rest = left;
        lot.iter().map(|entry| entry.song).collect()
    }

    fn took(&mut self, count: usize, time: Duration) {
        let share = TAKES.as_secs_f32() / time.as_secs_f32().max(0.001);
        self.0 = (count as f32 * share).clamp(*LOTS.start(), *LOTS.end());
    }
}

/// A playlist to keep on disk, and when its songs last changed.
type Wanted = (PlaylistId, Option<i64>);

/// Call once. Caches the playlists of the account and the ones pinned to the
/// sidebar, one after the other, once startup is over.
pub fn start(cx: &mut App) {
    cx.spawn(async move |cx| {
        let mut done = HashMap::new();
        let mut checked = Checked::default();
        let mut era = 0;
        cx.background_executor().timer(START).await;
        loop {
            let (now, wanted) = cx.update(|cx| (services(cx).era(), wanted(cx)));
            if std::mem::replace(&mut era, now) != now {
                done.clear();
                checked = Checked::default();
            }
            if round(wanted, now, &mut done, cx).await
                && let Err(error) = check(now, &mut checked, cx).await
            {
                log::info!("failed to check which songs can be played: {error}");
            }
            cx.background_executor().timer(ROUND).await;
        }
    })
    .detach();
}

/// The liked songs first, then pinned playlists, then the user's other ones.
fn wanted(cx: &App) -> Vec<Wanted> {
    let services = services(cx);
    if !services.settings.read(cx).service.keep_playlists {
        return Vec::new();
    }
    let library = services.library.read(cx);
    // Until the service has answered, it is unknown which ones have changed.
    if *library.playlists().phase() != Phase::Ready {
        return Vec::new();
    }
    let own = library.playlists().value().into_iter().flatten();
    let of_kind = |kind| {
        own.clone()
            .filter(move |it| it.kind == kind)
            .map(|it| it.id)
    };
    let pins = &services.arrangement.read(cx).layout().pins;
    let pinned = pins.iter().filter_map(|pin| match pin {
        Pin::Playlist(id) => Some(*id),
        _ => None,
    });
    let mut all: Vec<Wanted> = Vec::new();
    let liked = of_kind(PlaylistKind::Liked);
    for id in liked.chain(pinned).chain(of_kind(PlaylistKind::Own)) {
        if all.iter().all(|(other, _)| *other != id) {
            let changed = library.playlist(id).and_then(|it| it.songs_changed_at);
            all.push((id, changed));
        }
    }
    all
}

/// Stops when the account changes, and when the network is offline or slow.
/// Returns whether it got to the end.
async fn round(
    wanted: Vec<Wanted>,
    era: usize,
    done: &mut HashMap<PlaylistId, Option<i64>>,
    cx: &mut AsyncApp,
) -> bool {
    for (id, changed) in wanted {
        if done.get(&id) == Some(&changed) {
            continue;
        }
        let profile = cx.update(|cx| {
            let services = services(cx);
            let goes_on = services.era() == era && !services.network.read(cx).is_offline();
            goes_on.then(|| services.engine.profile())
        });
        let Some(profile) = profile else {
            return false;
        };
        let since = Instant::now();
        match keep(id, changed, &profile, cx).await {
            Ok(asked) => {
                done.insert(id, changed);
                if asked == 0 {
                    continue;
                }
                if since.elapsed() > SLOW * asked {
                    return false;
                }
            }
            Err(error) if error.is_gone() => {
                done.insert(id, changed);
            }
            Err(error) => {
                log::info!("failed to cache a playlist ahead of time: {error}");
                return false;
            }
        }
        cx.background_executor().timer(REST).await;
    }
    true
}

/// What [`check`] did in earlier rounds.
#[derive(Default)]
struct Checked {
    /// The playlists of the account as of the last round.
    playlists: Vec<Wanted>,
    /// Songs whose records cannot be read. They are not asked for again.
    unreadable: HashSet<SongId>,
}

/// Asks for the songs of the account's own playlists that no other request has
/// asked for in a week. Stops when the network is slow.
async fn check(era: usize, checked: &mut Checked, cx: &mut AsyncApp) -> Result<()> {
    let (profile, own) = cx.update(|cx| {
        let mut own = wanted(cx);
        own.retain(|(id, _)| is_own(*id, cx));
        (services(cx).engine.profile(), own)
    });
    if own.is_empty() || cx.update(|cx| services(cx).era() != era) {
        return Ok(());
    }
    if checked.playlists != own {
        let mut songs = Vec::new();
        let mut is_whole = true;
        for (id, _) in &own {
            match profile.cached_entries(*id).await? {
                Some(playlist) => songs.extend(playlist.entries.iter().map(|it| it.song)),
                None => is_whole = false,
            }
        }
        if is_whole {
            profile.watch_only(songs).await?;
            checked.playlists = own;
        } else {
            profile.watch_songs(songs).await?;
        }
    }
    let mut unchecked = profile.unchecked_songs().await?;
    unchecked.retain(|song| !checked.unreadable.contains(song));
    let mut lots: VecDeque<Vec<SongId>> = unchecked.chunks(CHECKED).map(Into::into).collect();
    while let Some(ids) = lots.pop_front() {
        cx.background_executor().timer(REST).await;
        if !has_room(true, cx).await || cx.update(|cx| services(cx).era() != era) {
            return Ok(());
        }
        let since = Instant::now();
        match ask_about(&ids, &profile, era, cx).await {
            Ok(missing) if missing.is_empty() => {}
            Ok(missing) => lots.push_back(missing),
            Err(error) if error.kind == ErrorKind::Protocol => checked.unreadable.extend(ids),
            Err(error) => return Err(error),
        }
        if since.elapsed() > SLOW {
            return Ok(());
        }
    }
    Ok(())
}

/// Requests songs and compares the answer with earlier ones. Returns those that
/// were missing in it, unless all were. Asking for them alone shows whether they
/// are gone or cannot be read: the second case is an error.
async fn ask_about(
    ids: &[SongId],
    profile: &Profile,
    era: usize,
    cx: &mut AsyncApp,
) -> Result<Vec<SongId>> {
    let songs = cx.update(|cx| services(cx).ask(|it| it.songs(ids.to_vec())));
    let songs = songs.await?;
    drop(profile.cache_songs(songs.clone()));
    let mut missing = Vec::new();
    if !songs.is_empty() {
        let there: HashSet<SongId> = songs.iter().map(|song| song.id).collect();
        missing.extend(ids.iter().filter(|id| !there.contains(id)));
    }
    let songs: Vec<_> = songs.into_iter().map(Arc::new).collect();
    cx.update(|cx| {
        if services(cx).era() == era {
            let loaded = services(cx).songs.clone();
            loaded.update(cx, |loaded, cx| loaded.renew(&songs, cx));
        }
        availability::compare(ids.to_vec(), songs, profile, cx);
    });
    Ok(missing)
}

fn is_own(id: PlaylistId, cx: &App) -> bool {
    let playlist = services(cx).library.read(cx).playlist(id);
    playlist.is_some_and(|it| matches!(it.kind, PlaylistKind::Liked | PlaylistKind::Own))
}

/// Makes sure that a playlist is on disk with all of its songs. Returns how
/// many requests that took.
async fn keep(
    id: PlaylistId,
    changed: Option<i64>,
    profile: &Profile,
    cx: &mut AsyncApp,
) -> Result<u32> {
    let mut asked = 0;
    let kept = profile.cached_playlist(id).await.ok().flatten();
    let kept = kept.filter(|kept| match changed {
        Some(_) => kept.value.summary.songs_changed_at == changed,
        None => kept.is_within(GOOD),
    });
    let entries: Arc<[TrackEntry]> = match kept {
        Some(kept) => kept.value.entries,
        None => {
            asked += 1;
            let playlist = cx.update(|cx| services(cx).ask(|it| it.playlist(id)));
            let playlist = playlist.await?;
            cx.update(|cx| {
                let library = services(cx).library.clone();
                library.update(cx, |library, cx| library.note_contents(&playlist, cx));
            });
            let entries = playlist.entries.clone();
            drop(profile.cache_playlist(playlist));
            entries
        }
    };
    let is_own = cx.update(|cx| is_own(id, cx));
    if is_own {
        availability::watch(&entries, profile);
    }
    let mut rest = &entries[..];
    let mut lot = Lot::new();
    while !rest.is_empty() {
        if !has_room(true, cx).await {
            return Err(Error::new(ErrorKind::Offline, "no network connection"));
        }
        let ids = lot.take(&mut rest);
        // A page may have loaded them by now.
        let known = profile.cached_songs(ids.clone()).await.unwrap_or_default();
        let known: HashSet<SongId> = known.iter().map(|song| song.value.id).collect();
        let missing: Vec<SongId> = ids.into_iter().filter(|id| !known.contains(id)).collect();
        if missing.is_empty() {
            continue;
        }
        asked += 1;
        let (count, since) = (missing.len(), Instant::now());
        let songs = cx.update(|cx| services(cx).ask(|it| it.songs(missing.clone())));
        let songs = songs.await?;
        drop(profile.cache_songs(songs.clone()));
        if is_own {
            let songs = songs.into_iter().map(Arc::new).collect();
            cx.update(|cx| availability::compare(missing, songs, profile, cx));
        }
        lot.took(count, since.elapsed());
    }
    if asked > 0 {
        cx.update(|cx| {
            let library = services(cx).library.clone();
            library.update(cx, |_, cx| cx.emit(LibraryEvent::Kept));
        });
    }
    Ok(asked)
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::made_up::{self, until};

    fn wait<T: 'static>(cx: &mut TestAppContext, task: Task<T>) -> T {
        until(cx, "the task", |_| task.is_ready());
        futures_lite::future::block_on(task)
    }

    /// Returns how many requests were made.
    fn keep_now(id: PlaylistId, changed: Option<i64>, cx: &mut TestAppContext) -> u32 {
        let keeping = cx.update(|cx| {
            let profile = services(cx).engine.profile();
            cx.spawn(async move |cx| keep(id, changed, &profile, cx).await)
        });
        wait(cx, keeping).expect("the mock service should answer")
    }

    #[gpui::test]
    fn a_playlist_is_kept_whole_and_not_asked_for_again(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let library = cx.read(|cx| services(cx).library.clone());
        until(cx, "the playlists", |cx| {
            *library.read(cx).playlists().phase() == Phase::Ready
        });
        let (id, changed) = cx.read(wanted)[0];
        let kind = library.read_with(cx, |library, _| library.playlist(id).map(|it| it.kind));
        assert_eq!(kind, Some(PlaylistKind::Liked));

        assert!(keep_now(id, changed, cx) >= 2);
        let profile = cx.read(|cx| services(cx).engine.profile());
        let kept = futures_lite::future::block_on(profile.cached_playlist(id));
        let kept = kept
            .expect("the store should be readable")
            .expect("the playlist should be cached")
            .value;
        assert!(kept.songs.len() * 10 > kept.entries.len() * 9);

        // Songs that are no longer in the catalog are requested again.
        let changed = kept.summary.songs_changed_at;
        assert!(keep_now(id, changed, cx) <= 1);
        // A changed list is requested again, but its songs are not.
        assert!(keep_now(id, Some(1), cx) <= 2);
    }

    #[gpui::test]
    fn every_song_of_the_account_is_checked(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let library = cx.read(|cx| services(cx).library.clone());
        until(cx, "the playlists", |cx| {
            *library.read(cx).playlists().phase() == Phase::Ready
        });
        let own = cx.read(|cx| {
            let own = wanted(cx).into_iter();
            own.filter(|(id, _)| is_own(*id, cx)).collect::<Vec<_>>()
        });
        for &(id, changed) in &own {
            keep_now(id, changed, cx);
        }
        let profile = cx.read(|cx| services(cx).engine.profile());
        let unchecked = || {
            let songs = futures_lite::future::block_on(profile.unchecked_songs());
            songs.expect("the store should be readable")
        };
        let ask = |ids: Vec<SongId>, cx: &mut TestAppContext| {
            let asking = cx.update(|cx| {
                let (era, profile) = (services(cx).era(), services(cx).engine.profile());
                cx.spawn(async move |cx| ask_about(&ids, &profile, era, cx).await)
            });
            wait(cx, asking).expect("the mock service should answer")
        };
        // The answers with the details were enough, except for the songs that were
        // missing there.
        let gone = unchecked();
        assert!((1..5).contains(&gone.len()));

        // This one is only on disk, as after an update from an older version.
        let old = SongId(100_001);
        drop(profile.watch_songs(vec![old]));
        let missing = ask(unchecked(), cx);
        assert_eq!(missing, gone);
        assert_eq!(unchecked(), gone);
        // They are not in an answer of their own either.
        assert!(ask(missing, cx).is_empty());
        assert!(unchecked().is_empty());
    }
}
