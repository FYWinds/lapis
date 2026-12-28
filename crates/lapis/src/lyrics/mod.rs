//! Lyrics of the current track. They are loaded once for all views that show
//! them. Also contains the view that follows playback.

pub mod capsule;
mod island;
mod sheet;
mod spring;
mod states;
mod view;

use std::collections::VecDeque;
use std::sync::Arc;

use gpui::{App, AsyncApp, Context, Entity, Task};
use lapis_model::{Answer, Error, ErrorKind, FileId, Load, Lyrics, Phase, Song, SongId, Track};
use lapis_store::{CacheKey, Profile};

pub use self::{
    island::Island,
    sheet::{Gap, GapKind, Moment, Sheet, Words, timed},
    states::{Lack, lack_chip, lack_row, lack_stage, lack_tag},
    view::{FocusPoint, LyricsView, Metrics, family},
};
use crate::app::network::Back;
use crate::data::days;
use crate::playing::playback::Playback;
use crate::services::{services, trusts_recent};

/// Number of lyrics kept in memory, so that going back to a recent song does
/// not send another request.
const KEPT: usize = 24;

/// How long a cached answer is used without asking the service again, in
/// milliseconds. Existing lyrics rarely change; missing ones may be added any
/// day.
const SETTLED: i64 = 30 * DAY;
const MISSING: i64 = DAY;
const DAY: i64 = 24 * 60 * 60 * 1000;

/// Where the lyrics of a track come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Song(SongId),
    /// The song exists only in the user's cloud drive.
    Cloud(SongId),
    /// Next to the file, otherwise from the matching song, if it is known. The
    /// lyrics in the tags of the file are only used if that song has none.
    File(FileId, Option<SongId>),
}

impl Place {
    /// Returns `None` for tracks that cannot have lyrics.
    fn of(track: Track, song: &Song) -> Option<Self> {
        match track {
            Track::Song(id) if song.is_only_in_cloud() => Some(Self::Cloud(id)),
            Track::Song(id) => Some(Self::Song(id)),
            Track::File(file) => Some(Self::File(file, (song.id.0 != 0).then_some(song.id))),
            Track::Episode(_) => None,
        }
    }

    /// Returns the song to request from the service, if there is one.
    fn online(self) -> Option<Online> {
        let (song, in_cloud) = match self {
            Self::Song(id) | Self::File(_, Some(id)) => (id, false),
            Self::Cloud(id) => (id, true),
            Self::File(_, None) => return None,
        };
        Some(Online { song, in_cloud })
    }
}

/// A song whose lyrics the service may have. Its answers are cached.
#[derive(Clone, Copy)]
struct Online {
    song: SongId,
    in_cloud: bool,
}

impl Online {
    fn key(self) -> CacheKey<Lyrics> {
        if self.in_cloud {
            CacheKey::cloud_lyrics(self.song)
        } else {
            CacheKey::lyrics(self.song)
        }
    }

    /// Returns the cached lyrics and whether they are still fresh at `now`.
    async fn kept(self, now: i64, profile: &Profile) -> Option<(Words, bool)> {
        let kept = profile.cached(self.key()).await.ok()??;
        let words = Words::from(kept.value);
        let will_do = will_do(&words, now - kept.saved_at);
        Some((words, will_do))
    }

    async fn ask(self, profile: &Profile, cx: &mut AsyncApp) -> Result<Words, Error> {
        let answer: Answer<Lyrics> = cx.update(|cx| {
            services(cx).ask(|it| {
                if self.in_cloud {
                    it.cloud_lyrics(self.song)
                } else {
                    it.lyrics(self.song)
                }
            })
        });
        let lyrics = answer.await?;
        // The write completes even though its result is dropped.
        drop(profile.cache(self.key(), lyrics.clone()));
        Ok(lyrics.into())
    }
}

/// Returns whether cached lyrics of this age can be used without a request.
fn will_do(words: &Words, age: i64) -> bool {
    let stays = match words {
        Words::Missing => MISSING,
        Words::Instrumental | Words::Written(_) => SETTLED,
    };
    // The age is negative if the clock was set back.
    (0..stays).contains(&age)
}

/// Loads the lyrics stored next to a local file.
async fn beside(place: Place, cx: &mut AsyncApp) -> Option<Words> {
    let Place::File(file, _) = place else {
        return None;
    };
    let sheet = cx.update(|cx| services(cx).engine.local().lyrics(file));
    let sheet = sheet.await.ok()??;
    Some(Lyrics::Written(sheet).into())
}

/// Loads the lyrics from the tags of a local file. The service often has better
/// ones, with timed words and a translation.
async fn embedded(place: Place, cx: &mut AsyncApp) -> Option<Words> {
    let Place::File(file, _) = place else {
        return None;
    };
    let sheet = cx.update(|cx| services(cx).engine.local().embedded_lyrics(file));
    let sheet = sheet.await.ok()??;
    Some(Lyrics::Written(sheet).into())
}

/// Replaces missing lyrics with those from the tags of the file, if it has any.
async fn or_embedded(words: Words, place: Place, cx: &mut AsyncApp) -> Words {
    match words {
        Words::Missing => embedded(place, cx).await.unwrap_or(Words::Missing),
        words => words,
    }
}

/// Returns where the lyrics of the next track come from, or `None` if the next
/// song is unknown or its lyrics cannot be requested from the service.
fn next_place(cx: &mut App) -> Option<Place> {
    let services = services(cx);
    let track = (services.playback.read(cx).snapshot().queue).following()?;
    let song = match track {
        Track::Song(id) => {
            let songs = services.songs.clone();
            let song = songs.read(cx).song(id).cloned();
            let song = song.or_else(|| services.engine.player().picked_song(id).map(Arc::new));
            if song.is_none() {
                songs.update(cx, |songs, cx| songs.want(std::iter::once(id), cx));
            }
            song?
        }
        Track::File(file) => Arc::new(services.engine.local_song(file)?),
        Track::Episode(_) => return None,
    };
    Place::of(track, &song).filter(|place| place.online().is_some())
}

/// The lyrics of the current track.
pub struct CurrentLyrics {
    /// The track the lyrics belong to, and their source once it is known.
    track: Option<Track>,
    place: Option<Place>,
    words: Load<Words>,
    /// The lyrics come from the cache and the service has not confirmed them
    /// yet. They still count as loaded, so nothing waits for the answer.
    is_old: bool,
    kept: VecDeque<(Place, Words)>,
    asking: Option<Task<()>>,
    /// The request for the lyrics of the next track, also once it is finished.
    ahead: Option<(Place, Task<()>)>,
    clock: fn() -> i64,
}

impl CurrentLyrics {
    pub fn new() -> Self {
        Self {
            track: None,
            place: None,
            words: Load::default(),
            is_old: false,
            kept: VecDeque::new(),
            asking: None,
            ahead: None,
            clock: days::stamp,
        }
    }

    /// Returns whether the lyrics belong to this track and not a previous one.
    pub fn is_of(&self, track: Option<Track>) -> bool {
        self.track == track
    }

    /// Creates the state for lyrics that are already known.
    pub fn given(song: SongId, words: Lyrics) -> Self {
        Self {
            track: Some(Track::Song(song)),
            place: Some(Place::Song(song)),
            words: Load::ready(words.into()),
            ..Self::new()
        }
    }

    /// Returns `None` until the lyrics are known, and for tracks that cannot
    /// have any.
    pub fn words(&self) -> Option<&Words> {
        self.words.value()
    }

    pub fn load(&self) -> &Load<Words> {
        &self.words
    }

    pub fn sheet(&self) -> Option<&Arc<Sheet>> {
        match self.words()? {
            Words::Written(sheet) => Some(sheet),
            _ => None,
        }
    }

    /// Returns why there are no lyrics to follow. `None` if there are some or
    /// if this is not known yet.
    pub fn lack(&self) -> Option<Lack> {
        match self.words()? {
            Words::Missing => Some(Lack::Missing),
            Words::Instrumental => Some(Lack::Instrumental),
            Words::Written(_) => None,
        }
    }

    pub fn start(&mut self, playback: &Entity<Playback>, cx: &mut Context<Self>) {
        cx.observe(playback, |this, _, cx| this.follow(cx)).detach();
        let network = services(cx).network.clone();
        cx.subscribe(&network, |this, _, _: &Back, cx| this.reconnected(cx))
            .detach();
        self.follow(cx);
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let playback = services(cx).playback.read(cx);
        let track = playback.track();
        let place = track
            .zip(playback.own_song())
            .and_then(|(it, song)| Place::of(it, song));
        if (self.track, self.place) != (track, place) {
            cx.notify();
            if self.turn(track, place) {
                self.ask(cx);
            }
        }
        self.look_ahead(cx);
    }

    /// Switches to another track, or to another source for the same track.
    /// Returns whether the lyrics have to be requested.
    fn turn(&mut self, track: Option<Track>, place: Option<Place>) -> bool {
        // Pending requests are for the previous source.
        (self.asking, self.ahead) = (None, None);
        // The new source may have lyrics that the previous one did not.
        if self.track != track || self.lack().is_some() {
            self.words.clear();
            self.is_old = false;
        }
        (self.track, self.place) = (track, place);
        if let Some(words) = place.and_then(|place| self.remembered(place)) {
            self.words = Load::ready(words.clone());
            self.is_old = false;
            return false;
        }
        !matches!(track, None | Some(Track::Episode(_)))
    }

    fn remembered(&self, place: Place) -> Option<&Words> {
        let kept = self.kept.iter().find(|(from, _)| *from == place);
        kept.map(|(_, words)| words)
    }

    fn remember(&mut self, from: Place, words: Words) {
        self.kept.retain(|(other, _)| *other != from);
        self.kept.truncate(KEPT - 1);
        self.kept.push_front((from, words));
    }

    fn heard(&mut self, from: Place, answer: Result<Words, Error>) {
        match answer {
            Ok(words) => {
                let words = self.show(words, false);
                self.remember(from, words);
            }
            Err(error) if self.is_old => log::info!("showing possibly outdated lyrics: {error}"),
            Err(error) => self.words.finish(Err(error)),
        }
    }

    /// Views lay out every new sheet from scratch, even if its contents are the
    /// same. The existing sheet is therefore kept if it is equal.
    fn show(&mut self, words: Words, is_old: bool) -> Words {
        let there = self.words.value().filter(|there| **there == words);
        let words = there.cloned().unwrap_or(words);
        self.words = Load::ready(words.clone());
        self.is_old = is_old;
        words
    }

    fn reconnected(&mut self, cx: &mut Context<Self>) {
        self.ahead = None;
        let error = self.words.error();
        let is_offline = error.is_some_and(|error| error.kind == ErrorKind::Offline);
        if self.asking.is_none() && (self.is_old || is_offline) {
            self.ask(cx);
        } else {
            self.look_ahead(cx);
        }
    }

    /// Requests the lyrics again after a failure.
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        if matches!(self.words.phase(), Phase::Failed(_)) {
            self.ask(cx);
        }
    }

    fn ask(&mut self, cx: &mut Context<Self>) {
        if self.words.value().is_none() {
            self.words.begin();
        }
        cx.notify();
        // The request starts once the song is known.
        let Some(place) = self.place else {
            return;
        };
        // The user may have switched accounts by the time the answer arrives.
        let profile = services(cx).engine.profile();
        let now = (self.clock)();
        let trusts = trusts_recent(cx);
        self.asking = Some(cx.spawn(async move |this, cx| {
            // Shows lyrics until the service has answered.
            let show = |words, cx: &mut AsyncApp| {
                let _ = this.update(cx, |this, cx| {
                    this.show(words, true);
                    cx.notify();
                });
            };
            let mut has_kept = false;
            let answer = match (beside(place, cx).await, place.online()) {
                (Some(words), _) => Ok(words),
                (None, None) => Ok(Words::Missing),
                (None, Some(online)) => match online.kept(now, &profile).await {
                    Some((words, true)) if trusts => Ok(words),
                    Some((words, _)) => {
                        has_kept = !matches!(words, Words::Missing);
                        show(or_embedded(words, place, cx).await, cx);
                        online.ask(&profile, cx).await
                    }
                    None => online.ask(&profile, cx).await,
                },
            };
            let answer = match answer {
                Ok(words) => Ok(or_embedded(words, place, cx).await),
                Err(error) => {
                    if !has_kept && let Some(words) = embedded(place, cx).await {
                        show(words, cx);
                    }
                    Err(error)
                }
            };
            let _ = this.update(cx, |this, cx| {
                // `asking` is this task, which must not be dropped while it is
                // still running.
                this.asking.take().into_iter().for_each(Task::detach);
                this.heard(place, answer);
                this.look_ahead(cx);
                cx.notify();
            });
        }));
    }

    /// Loads the lyrics of the next track once those of the current one are
    /// there, so that they show up immediately even on a slow network.
    fn look_ahead(&mut self, cx: &mut Context<Self>) {
        let is_offline = services(cx).network.read(cx).is_offline();
        if self.asking.is_some() || self.words.value().is_none() || is_offline {
            return;
        }
        let Some(place) = next_place(cx) else {
            return;
        };
        let is_looked_for = self.ahead.as_ref().is_some_and(|(it, _)| *it == place);
        if is_looked_for || self.place == Some(place) || self.remembered(place).is_some() {
            return;
        }
        let profile = services(cx).engine.profile();
        let now = (self.clock)();
        let looking = cx.spawn(async move |this, cx| {
            let words = match (beside(place, cx).await, place.online()) {
                (Some(words), _) => Some(words),
                (None, None) => None,
                (None, Some(online)) => match online.kept(now, &profile).await {
                    // Outdated lyrics are requested when they are shown.
                    Some((words, will_do)) => will_do.then_some(words),
                    None => online.ask(&profile, cx).await.ok(),
                },
            };
            if let Some(words) = words {
                let words = or_embedded(words, place, cx).await;
                let _ = this.update(cx, |this, _| this.remember(place, words));
            }
        });
        self.ahead = Some((place, looking));
    }

    /// Resets everything after an account switch, because another account has
    /// access to different songs.
    pub fn forget(&mut self, cx: &mut Context<Self>) {
        *self = Self {
            clock: self.clock,
            ..Self::new()
        };
        self.follow(cx);
    }
}

/// Returns the display settings for lyrics.
fn choices(cx: &App) -> lapis_store::settings::Lyrics {
    services(cx).settings.read(cx).lyrics.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_turns_out_to_be_a_song_is_asked_about_again() {
        let file = FileId(7);
        let track = Some(Track::File(file));
        let (unknown, known) = (Place::File(file, None), Place::File(file, Some(SongId(1))));
        let mut lyrics = CurrentLyrics::new();
        assert!(lyrics.turn(track, Some(unknown)));
        lyrics.heard(unknown, Ok(Words::Missing));

        assert!(lyrics.turn(track, Some(known)));
        assert!(lyrics.words().is_none());
        lyrics.heard(known, Ok(Words::Instrumental));
        assert!(!lyrics.turn(track, Some(known)));
        assert!(matches!(lyrics.words(), Some(Words::Instrumental)));
    }
}

#[cfg(all(test, feature = "devtools"))]
mod window_tests {
    use std::thread;
    use std::time::{Duration, Instant};

    use futures_lite::future::block_on;
    use gpui::TestAppContext;
    use lapis_files::{ExtraTags, Item};
    use lapis_fixtures::{Scene, Verses};
    use lapis_model::{CloudFile, Origin, Quality};
    use lapis_player::queue::Source;

    use super::*;
    use crate::made_up::{self, until};

    #[gpui::test]
    fn words_heard_once_do_without_the_service(cx: &mut TestAppContext) {
        let world = made_up::start(cx);
        world.backend.set_verses(Verses::Words);
        let (playback, lyrics) = cx.read(|cx| {
            let services = services(cx);
            (services.playback.clone(), services.lyrics.clone())
        });
        let source = Source {
            origin: Origin::Other,
            name: "list".into(),
            scene: lapis_model::Scene::Elsewhere,
        };
        playback.update(cx, |playback, cx| {
            playback.play_list(vec![SongId(100_000).into()], Some(0), source, cx);
        });
        let is_there = |cx: &App| {
            let lyrics = lyrics.read(cx);
            lyrics.asking.is_none() && lyrics.sheet().is_some()
        };
        until(cx, "the lyrics", is_there);
        // Simulates a restart: only the cache on disk remains.
        let start_anew = |clock: fn() -> i64, cx: &mut TestAppContext| {
            lyrics.update(cx, |lyrics, cx| {
                lyrics.clock = clock;
                lyrics.forget(cx);
                assert!(lyrics.words().is_none());
            });
            until(cx, "the lyrics after a restart", is_there);
        };
        world.backend.set_scene(Scene::Offline);

        start_anew(days::stamp, cx);
        assert_eq!(world.backend.sung().len(), 1);

        // They are outdated by then, but better than none.
        start_anew(|| days::stamp() + 31 * DAY, cx);
        assert_eq!(world.backend.sung().len(), 2);
        lyrics.read_with(cx, |lyrics, _| {
            assert_eq!(lyrics.load().phase(), &Phase::Ready);
        });
        // The network is back.
        world.backend.set_scene(Scene::Usual);
        cx.executor().advance_clock(Duration::from_secs(15));
        until(cx, "an answer", |cx| {
            is_there(cx) && !lyrics.read(cx).is_old
        });
    }

    #[gpui::test]
    fn lyrics_in_the_tags_are_the_last_choice(cx: &mut TestAppContext) {
        let world = made_up::start(cx);
        world.backend.set_verses(Verses::Words);
        let song = lapis_fixtures::picks(SongId(100_321), 1).songs.remove(0);
        let id = song.id;
        let item = Item::Cloud(CloudFile {
            song,
            matched: true,
            name: "a.mp3".into(),
            // Long enough not to be left out as a short sound.
            size: 1_500_000,
            bitrate: 320_000,
            added_at: None,
        });
        let engine = cx.update(|cx| services(cx).engine.weak().upgrade().expect("the engine"));
        let downloads = engine.downloads();
        drop(downloads.add(vec![item], Quality::Standard));
        until(cx, "the download", |_| downloads.state().files().len() == 1);
        let file = downloads.state().files()[0].clone();
        let mut tags = ExtraTags::default();
        tags.set_lyric_text("[00:01.00]tag");
        let added = block_on(downloads.add_tags(file.id, tags));
        assert_eq!(added.expect("an answer"), Ok(true));

        // A folder of the user, without a lyrics file.
        let dir = tempfile::tempdir().expect("a directory");
        std::fs::copy(&file.path, dir.path().join("a.mp3")).expect("a copy");
        let local = engine.local();
        drop(local.add_folder(dir.path()));
        // The application is not notified of this.
        let begun = Instant::now();
        while local.state().songs.all().is_empty() {
            assert!(begun.elapsed() < Duration::from_secs(20));
            thread::sleep(Duration::from_millis(5));
        }
        let file = local.state().songs.all()[0].clone();
        assert_eq!(file.online.song().map(|song| song.id), Some(id));

        let (playback, lyrics) = cx.read(|cx| {
            let services = services(cx);
            (services.playback.clone(), services.lyrics.clone())
        });
        let is_embedded = |cx: &App| {
            let sheet = lyrics.read(cx).sheet();
            sheet.map(|sheet| &*sheet.lines[0].text == "tag")
        };
        let source = Source {
            origin: Origin::Other,
            name: "list".into(),
            scene: lapis_model::Scene::Elsewhere,
        };
        // The service cannot be reached.
        world.backend.set_scene(Scene::Offline);
        playback.update(cx, |playback, cx| {
            playback.play_list(vec![Track::File(file.id).into()], Some(0), source, cx);
        });
        until(cx, "the lyrics from the tags", |cx| {
            is_embedded(cx) == Some(true) && lyrics.read(cx).asking.is_none()
        });

        world.backend.set_scene(Scene::Usual);
        lyrics.update(cx, |lyrics, cx| lyrics.forget(cx));
        until(cx, "the lyrics of the service", |cx| {
            is_embedded(cx) == Some(false)
        });

        // The service no longer has any.
        world.backend.set_verses(Verses::Missing);
        lyrics.update(cx, |lyrics, cx| {
            lyrics.clock = || days::stamp() + 31 * DAY;
            lyrics.forget(cx);
        });
        until(cx, "the lyrics from the tags again", |cx| {
            is_embedded(cx) == Some(true)
        });
    }
}
