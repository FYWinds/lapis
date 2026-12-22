//! Getting playlists onto the disk before somebody needs them, so that they open
//! at once on a bad network and also without one.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{App, AsyncApp, Context, Task};
use lapis_model::{Phase, Playlist, PlaylistId, PlaylistKind, Result, SongId, TrackEntry};
use lapis_store::{Pin, Profile};

use crate::services::services;

/// So many songs are asked for at once.
const LOT: usize = 500;
/// A page that opens asks for what is on screen first.
const SETTLED: Duration = Duration::from_secs(2);
/// The start has enough to load.
const START: Duration = Duration::from_secs(30);
/// Between two looks at what has changed.
const ROUND: Duration = Duration::from_secs(20 * 60);
/// Between two playlists.
const REST: Duration = Duration::from_secs(3);
/// A network that takes this long for an answer has better things to do.
const SLOW: Duration = Duration::from_secs(6);
/// What is not known to have changed is good for this long.
const GOOD: Duration = Duration::from_secs(24 * 60 * 60);

/// Gets what is missing or old of the songs of a playlist somebody looks at.
/// Dropping the task ends it.
pub fn complete<P: 'static>(playlist: &Playlist, cx: &mut Context<P>) -> Task<()> {
    let entries = playlist.entries.clone();
    cx.spawn(async move |_, cx| {
        cx.background_executor().timer(SETTLED).await;
        for lot in entries.chunks(LOT) {
            let ids = lot.iter().map(|entry| entry.song).collect();
            let asked = cx.update(|cx| {
                let services = services(cx);
                if services.network.read(cx).is_offline() {
                    return None;
                }
                let songs = services.songs.clone();
                Some(songs.update(cx, |songs, cx| songs.fetch(ids, cx)))
            });
            let Some(asked) = asked else {
                return;
            };
            asked.await;
        }
    })
}

/// A playlist that is to be on the disk, and when its songs last changed.
type Wanted = (PlaylistId, Option<i64>);

/// Call once. Keeps the playlists of the account, and the ones in the sidebar,
/// one after the other and not before the start is over.
pub fn start(cx: &mut App) {
    cx.spawn(async move |cx| {
        let mut done = HashMap::new();
        let mut era = 0;
        cx.background_executor().timer(START).await;
        loop {
            let (now, wanted) = cx.update(|cx| (services(cx).era(), wanted(cx)));
            if std::mem::replace(&mut era, now) != now {
                done.clear();
            }
            round(wanted, now, &mut done, cx).await;
            cx.background_executor().timer(ROUND).await;
        }
    })
    .detach();
}

/// The liked songs first, then what is pinned, then the others.
fn wanted(cx: &App) -> Vec<Wanted> {
    let services = services(cx);
    let library = services.library.read(cx);
    // Until the service has told, it is not known what has changed.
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

/// Ends when somebody else signs in, and when the network is not good.
async fn round(
    wanted: Vec<Wanted>,
    era: usize,
    done: &mut HashMap<PlaylistId, Option<i64>>,
    cx: &mut AsyncApp,
) {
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
            return;
        };
        let since = Instant::now();
        match keep(id, changed, &profile, cx).await {
            Ok(asked) => {
                done.insert(id, changed);
                if asked == 0 {
                    continue;
                }
                if since.elapsed() > SLOW * asked {
                    return;
                }
            }
            Err(error) if error.is_gone() => {
                done.insert(id, changed);
            }
            Err(error) => {
                log::info!("a playlist is not kept for later: {error}");
                return;
            }
        }
        cx.background_executor().timer(REST).await;
    }
}

/// Has one on the disk with all of its songs. Says how many questions that
/// took.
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
            let entries = playlist.entries.clone();
            drop(profile.cache_playlist(playlist));
            entries
        }
    };
    let ids: Vec<SongId> = entries.iter().map(|entry| entry.song).collect();
    let known = profile.cached_songs(ids.clone()).await.unwrap_or_default();
    let known: HashSet<SongId> = known.iter().map(|song| song.value.id).collect();
    let missing: Vec<SongId> = ids.into_iter().filter(|id| !known.contains(id)).collect();
    for lot in missing.chunks(LOT) {
        asked += 1;
        let songs = cx.update(|cx| services(cx).ask(|it| it.songs(lot.to_vec())));
        drop(profile.cache_songs(songs.await?));
    }
    Ok(asked)
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::made_up::{self, until};

    fn wait<T: 'static>(cx: &mut TestAppContext, task: Task<T>) -> T {
        until(cx, "it is done", |_| task.is_ready());
        futures_lite::future::block_on(task)
    }

    /// How many questions it took.
    fn keep_now(id: PlaylistId, changed: Option<i64>, cx: &mut TestAppContext) -> u32 {
        let keeping = cx.update(|cx| {
            let profile = services(cx).engine.profile();
            cx.spawn(async move |cx| keep(id, changed, &profile, cx).await)
        });
        wait(cx, keeping).expect("the made-up service answers")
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
        let kept = kept.expect("the disk works").expect("it is there").value;
        assert!(kept.songs.len() * 10 > kept.entries.len() * 9);

        // What the catalogue does not have any more is asked about again.
        let changed = kept.summary.songs_changed_at;
        assert!(keep_now(id, changed, cx) <= 1);
        // The list is asked for when it changed, but not its songs.
        assert!(keep_now(id, Some(1), cx) <= 2);
    }
}
