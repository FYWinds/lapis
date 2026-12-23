//! The words of what plays: getting them once for everything that shows them,
//! and the view that sings along.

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

/// Going back to a song just heard must not ask again.
const KEPT: usize = 24;

/// The service is not asked about what it said so lately, in milliseconds.
/// Words that are written hardly change; missing ones may be written any day.
const SETTLED: i64 = 30 * DAY;
const MISSING: i64 = DAY;
const DAY: i64 = 24 * 60 * 60 * 1000;

/// Where the words of a track are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Song(SongId),
    /// Only the user's own drive knows the song.
    Cloud(SongId),
    /// Beside the file, or else with the song it is, if that is known.
    File(FileId, Option<SongId>),
}

impl Place {
    /// `None` for what has no words to have.
    fn of(track: Track, song: &Song) -> Option<Self> {
        match track {
            Track::Song(id) if song.is_only_in_cloud() => Some(Self::Cloud(id)),
            Track::Song(id) => Some(Self::Song(id)),
            Track::File(file) => Some(Self::File(file, (song.id.0 != 0).then_some(song.id))),
            Track::Episode(_) => None,
        }
    }

    /// What the service can be asked about.
    fn online(self) -> Option<Online> {
        let (song, in_cloud) = match self {
            Self::Song(id) | Self::File(_, Some(id)) => (id, false),
            Self::Cloud(id) => (id, true),
            Self::File(_, None) => return None,
        };
        Some(Online { song, in_cloud })
    }
}

/// A song whose words the service may have. What it says is kept.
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

    /// What it said before, and whether that will do at `now`.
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
        // It is written whether or not anybody waits.
        drop(profile.cache(self.key(), lyrics.clone()));
        Ok(lyrics.into())
    }
}

/// Whether words that were kept so long ago need not be asked for again.
fn will_do(words: &Words, age: i64) -> bool {
    let stays = match words {
        Words::Missing => MISSING,
        Words::Instrumental | Words::Written(_) => SETTLED,
    };
    // Not when the clock was set back.
    (0..stays).contains(&age)
}

/// The words that lie beside a file.
async fn beside(place: Place, cx: &mut AsyncApp) -> Option<Words> {
    let Place::File(file, _) = place else {
        return None;
    };
    let sheet = cx.update(|cx| services(cx).engine.local().lyrics(file));
    let sheet = sheet.await.ok()??;
    Some(Lyrics::Written(sheet).into())
}

/// Where the words of what plays next are, unless nobody knows, or they are
/// nowhere to be asked for.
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

/// The words of the current track.
pub struct CurrentLyrics {
    /// The track they are of, and where they come from once that is known.
    track: Option<Track>,
    place: Option<Place>,
    words: Load<Words>,
    /// They were kept for long, and the service has not said since that they
    /// are still the same. They count as there: nobody has to wait for it.
    is_old: bool,
    kept: VecDeque<(Place, Words)>,
    asking: Option<Task<()>>,
    /// Those of what plays next, once they were looked for.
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

    /// The words of a song that nobody has to be asked for.
    pub fn given(song: SongId, words: Lyrics) -> Self {
        Self {
            track: Some(Track::Song(song)),
            place: Some(Place::Song(song)),
            words: Load::ready(words.into()),
            ..Self::new()
        }
    }

    /// `None` as long as nobody knows, and for what has no words to have.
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

    /// Whether it is certain that there is nothing to sing along with, and why.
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
        // The details can still be those of the song before.
        let is_its = |song: &&Arc<Song>| match track {
            Some(Track::Song(id)) => song.id == id,
            _ => true,
        };
        let song = playback.song().filter(is_its);
        let place = track.zip(song).and_then(|(it, song)| Place::of(it, song));
        if (self.track, self.place) != (track, place) {
            cx.notify();
            if self.turn(track, place) {
                self.ask(cx);
            }
        }
        self.look_ahead(cx);
    }

    /// Goes over to another track, or to where the words of this one are. Says
    /// whether they have to be asked for.
    fn turn(&mut self, track: Option<Track>, place: Option<Place>) -> bool {
        // What was asked for is from another place now.
        (self.asking, self.ahead) = (None, None);
        // The other place may have what this one lacks.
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
            Err(error) if self.is_old => log::info!("the words may be old: {error}"),
            Err(error) => self.words.finish(Err(error)),
        }
    }

    /// Whoever shows a sheet lays out another one anew, also if it says the
    /// same: then the one that is there stays.
    fn show(&mut self, words: Words, is_old: bool) -> Words {
        let there = self.words.value().filter(|there| **there == words);
        let words = there.cloned().unwrap_or(words);
        self.words = Load::ready(words.clone());
        self.is_old = is_old;
        words
    }

    /// The network is back.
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

    /// Asks again after a failure.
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
        // It is asked once the song is known.
        let Some(place) = self.place else {
            return;
        };
        // Somebody else may be signed in when the answer is there.
        let profile = services(cx).engine.profile();
        let now = (self.clock)();
        let trusts = trusts_recent(cx);
        self.asking = Some(cx.spawn(async move |this, cx| {
            let answer = match (beside(place, cx).await, place.online()) {
                (Some(words), _) => Ok(words),
                (None, None) => Ok(Words::Missing),
                (None, Some(online)) => match online.kept(now, &profile).await {
                    Some((words, true)) if trusts => Ok(words),
                    Some((words, _)) => {
                        let _ = this.update(cx, |this, cx| {
                            this.show(words, true);
                            cx.notify();
                        });
                        online.ask(&profile, cx).await
                    }
                    None => online.ask(&profile, cx).await,
                },
            };
            let _ = this.update(cx, |this, cx| {
                // This is the end of that task, which must not be dropped while
                // it runs.
                this.asking.take().into_iter().for_each(Task::detach);
                this.heard(place, answer);
                this.look_ahead(cx);
                cx.notify();
            });
        }));
    }

    /// Gets the words of what plays next, once those of what plays now are
    /// there: then they are there at once, however slow the network is.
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
                    // Old ones are asked for when they are shown.
                    Some((words, will_do)) => will_do.then_some(words),
                    None => online.ask(&profile, cx).await.ok(),
                },
            };
            if let Some(words) = words {
                let _ = this.update(cx, |this, _| this.remember(place, words));
            }
        });
        self.ahead = Some((place, looking));
    }

    /// Another account sees other songs.
    pub fn forget(&mut self, cx: &mut Context<Self>) {
        *self = Self {
            clock: self.clock,
            ..Self::new()
        };
        self.follow(cx);
    }
}

/// The settings about how words are shown.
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
        lyrics.heard(known, Ok(Words::Instrumental));
        assert!(!lyrics.turn(track, Some(unknown)));
        assert!(matches!(lyrics.words(), Some(Words::Missing)));
        assert!(!lyrics.turn(track, Some(known)));
        assert!(matches!(lyrics.words(), Some(Words::Instrumental)));
    }

    #[test]
    fn missing_words_are_asked_for_again_sooner() {
        for (words, days) in [(Words::Missing, 1), (Words::Instrumental, 30)] {
            assert!(will_do(&words, 0) && will_do(&words, days * DAY - 1));
            assert!(!will_do(&words, days * DAY) && !will_do(&words, -1));
        }
    }
}

#[cfg(all(test, feature = "devtools"))]
mod window_tests {
    use gpui::{App, TestAppContext};
    use lapis_fixtures::{Scene, Verses};
    use lapis_model::Origin;
    use lapis_player::queue::{Candidate, Source};

    use super::*;
    use crate::made_up::{self, World, until};

    fn play(songs: &[SongId], cx: &mut TestAppContext) {
        let source = Source {
            origin: Origin::Other,
            name: "list".into(),
            scene: lapis_model::Scene::Elsewhere,
        };
        let songs = songs.iter().map(|&id| Candidate::from(id)).collect();
        let playback = cx.read(|cx| services(cx).playback.clone());
        playback.update(cx, |playback, cx| {
            playback.play_list(songs, Some(0), source, cx);
        });
    }

    fn songs(count: u64) -> Vec<SongId> {
        let songs = lapis_fixtures::picks(SongId(100_000), count).songs;
        songs.iter().map(|song| song.id).collect()
    }

    fn sheet(cx: &App) -> Option<Arc<Sheet>> {
        services(cx).lyrics.read(cx).sheet().cloned()
    }

    fn is_settled(cx: &App) -> bool {
        let lyrics = services(cx).lyrics.read(cx);
        lyrics.asking.is_none() && !lyrics.load().is_loading()
    }

    /// Like the next start: only what is on the disk is still there.
    fn start_anew(clock: fn() -> i64, cx: &mut TestAppContext) {
        let lyrics = cx.read(|cx| services(cx).lyrics.clone());
        lyrics.update(cx, |lyrics, cx| {
            lyrics.clock = clock;
            lyrics.forget(cx);
        });
    }

    fn after_a_month() -> i64 {
        days::stamp() + 31 * DAY
    }

    /// A song plays whose words were heard once.
    fn heard_once(cx: &mut TestAppContext) -> (World, SongId, Arc<Sheet>) {
        let world = made_up::start(cx);
        world.backend.set_verses(Verses::Words);
        let song = songs(1)[0];
        play(&[song], cx);
        until(cx, "the words", |cx| sheet(cx).is_some());
        let words = cx.read(sheet).expect("they are there");
        assert_eq!(world.backend.sung(), [song]);
        (world, song, words)
    }

    #[gpui::test]
    fn words_heard_lately_are_there_without_the_service(cx: &mut TestAppContext) {
        let (world, song, words) = heard_once(cx);
        world.backend.set_scene(Scene::Offline);
        start_anew(days::stamp, cx);
        assert_eq!(cx.read(sheet), None);
        until(cx, "the words again", |cx| sheet(cx).is_some());
        until(cx, "an end", is_settled);
        assert_eq!(cx.read(sheet), Some(words));
        assert_eq!(world.backend.sung(), [song]);
    }

    #[gpui::test]
    fn old_words_are_shown_and_change_only_if_others_come(cx: &mut TestAppContext) {
        let (world, song, words) = heard_once(cx);
        start_anew(after_a_month, cx);
        until(cx, "the old words", |cx| sheet(cx).is_some());
        let old = cx.read(sheet).expect("they are there");
        assert!(cx.read(|cx| services(cx).lyrics.read(cx).is_old));
        assert_eq!(old, words);
        until(cx, "the answer", is_settled);
        assert_eq!(world.backend.sung(), [song, song]);
        let now = cx.read(sheet).expect("they are there");
        assert!(Arc::ptr_eq(&old, &now), "the view would lay it out anew");

        world.backend.set_verses(Verses::Translated);
        start_anew(after_a_month, cx);
        until(cx, "the old words", |cx| sheet(cx).is_some());
        assert_eq!(cx.read(sheet), Some(old));
        until(cx, "the answer", is_settled);
        assert_ne!(cx.read(sheet), Some(words));
    }

    #[gpui::test]
    fn old_words_stay_when_the_service_does_not_answer(cx: &mut TestAppContext) {
        let (world, _, words) = heard_once(cx);
        world.backend.set_scene(Scene::Offline);
        start_anew(after_a_month, cx);
        until(cx, "the failure", |cx| {
            is_settled(cx) && sheet(cx).is_some()
        });
        assert_eq!(world.backend.sung().len(), 2);
        cx.read(|cx| {
            let lyrics = services(cx).lyrics.read(cx);
            assert_eq!(lyrics.load().phase(), &Phase::Ready);
        });
        assert_eq!(cx.read(sheet), Some(words));

        // They are not given up on.
        world.backend.set_scene(Scene::Usual);
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(15));
        until(cx, "an answer", |cx| {
            is_settled(cx) && !services(cx).lyrics.read(cx).is_old
        });
    }

    #[gpui::test]
    fn the_words_of_the_next_song_are_there_before_it_plays(cx: &mut TestAppContext) {
        let world = made_up::start(cx);
        world.backend.set_verses(Verses::Words);
        let songs = songs(3);
        play(&songs, cx);
        until(cx, "those of the next one", |cx| {
            services(cx).lyrics.read(cx).kept.len() == 2
        });
        assert_eq!(world.backend.sung(), songs[..2]);

        world.backend.set_scene(Scene::Offline);
        cx.read(|cx| services(cx).engine.player().next());
        let lyrics = cx.read(|cx| services(cx).lyrics.clone());
        until(cx, "the next one", |cx| {
            let lyrics = lyrics.read(cx);
            lyrics.track == Some(Track::Song(songs[1])) && lyrics.sheet().is_some()
        });
        assert_eq!(
            world
                .backend
                .sung()
                .iter()
                .filter(|it| **it == songs[1])
                .count(),
            1
        );
    }

    #[gpui::test]
    fn nothing_is_got_ahead_without_a_network(cx: &mut TestAppContext) {
        let world = made_up::start(cx);
        world.backend.set_verses(Verses::Words);
        let songs = songs(2);
        play(&songs[..1], cx);
        until(cx, "the words", |cx| sheet(cx).is_some());

        world.backend.set_scene(Scene::Offline);
        let lost = Error::new(ErrorKind::Offline, "");
        cx.read(|cx| services(cx).engine.heard(&lost));
        until(cx, "no network", |cx| {
            services(cx).network.read(cx).is_offline()
        });
        play(&songs, cx);
        until(cx, "the longer list", |cx| {
            let playback = services(cx).playback.read(cx);
            playback.snapshot().queue.following() == Some(Track::Song(songs[1]))
        });
        cx.run_until_parked();
        assert_eq!(world.backend.sung(), songs[..1]);
    }
}
