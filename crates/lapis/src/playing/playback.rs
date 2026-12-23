//! What plays, for the interface.

use std::{sync::Arc, time::Duration, time::Instant};

use gpui::{App, Context, EventEmitter, Task};
use lapis_files::Item;
use lapis_model::{
    Episode, EpisodeId, Error, ErrorKind, Origin, PlayMode, PlayState, PlaylistKind,
    PlaylistSummary, Quality, Scene, Song, SongId, Track,
};
use lapis_player::{
    Player, Position, Setback, SetbackKind, Snapshot, Timer,
    queue::{Candidate, Queue, Refused, Source},
};
use lapis_store::EpisodeProgress;
use lapis_ui::{IconName, ShownToast, Toast, ToastTone, format, show_toast, toast};

use crate::engine::{Engine, EpisodeSpot};
use crate::playing::{introduction::Chapters, roaming};
use crate::services::services;
use crate::shell::{navigator, route::Route};
use crate::text::{common, playing as text};
use crate::words;

/// The ones that need less of a membership first.
pub const QUALITIES: [Quality; 10] = [
    Quality::Standard,
    Quality::Higher,
    Quality::ExHigh,
    Quality::Lossless,
    Quality::HiRes,
    Quality::JyEffect,
    Quality::Dolby,
    Quality::JyMaster,
    Quality::Sky,
    Quality::Vivid,
];
/// How often it is written down how far a song has come, in seconds.
const KEEP_EVERY: u32 = 5;
/// Whoever goes through the modes does not want the one in passing that asks the
/// service for songs.
const HEART_WAITS: Duration = Duration::from_millis(600);

/// What is known about a track.
enum Details {
    None,
    Song(Arc<Song>),
    Episode {
        episode: Arc<Episode>,
        chapters: Chapters,
    },
    /// It is an episode, and could not be loaded.
    Lost,
}

impl From<Option<Arc<Song>>> for Details {
    fn from(song: Option<Arc<Song>>) -> Self {
        song.map_or(Self::None, Self::Song)
    }
}

/// Another song, the same one from elsewhere, or it plays instead of being
/// paused; or roaming got somewhere. What rests on it need not follow every
/// second that passes.
pub struct Turned;

/// Follows the player: it notifies when anything about it changes, and once a
/// second while something plays. What the player is to do goes to the player
/// itself, or through [`play`](Self::play) for a list.
pub struct Playback {
    snapshot: Snapshot,
    /// Those of the track before, if it was of the same kind, until there are
    /// any of the current one.
    details: Details,
    /// Another track is there that has not begun to play yet.
    is_new: bool,
    /// Where the current episode was last seen, and from where it went on.
    spot: Option<EpisodeSpot>,
    resumed: Option<Duration>,
    /// The message about that.
    said: Option<ShownToast>,
    /// The user has said where this one is to begin.
    placed: Option<Track>,
    /// The mode the user chose, until the player has it.
    chosen: Option<PlayMode>,
    looking: Task<()>,
    ticking: Task<()>,
    choosing: Task<()>,
    /// It only looks as if something played, from the beginning again whenever
    /// it is over.
    pretends: Option<Pretended>,
}

/// Since when a song that nobody plays would have played.
#[derive(Clone, Copy)]
struct Pretended {
    since: Instant,
    length: Duration,
}

impl EventEmitter<Turned> for Playback {}

/// Where a playlist is played from.
pub fn source(playlist: &PlaylistSummary) -> Source {
    Source {
        origin: Origin::Playlist(playlist.id),
        name: playlist.title.clone(),
        scene: match playlist.kind {
            PlaylistKind::Liked => Scene::Liked,
            _ => Scene::Elsewhere,
        },
    }
}

/// Whether it is on its way through a song, or about to be.
fn is_moving(state: &PlayState) -> bool {
    matches!(state, PlayState::Playing | PlayState::Loading)
}

/// Roaming came to the last song there was, and to no other.
fn no_next(error: &Error, again: fn(&Player)) -> Toast {
    words::failed(text::next_not_loaded(), error).action(common::retry(), move |_, cx| {
        again(services(cx).engine.player())
    })
}

fn setback(setback: &Setback) -> Toast {
    let title = match setback.kind {
        SetbackKind::Heartbeat => {
            return Toast::new(text::heartbeat_failed()).tone(ToastTone::Error);
        }
        SetbackKind::Roam => text::roaming_failed(),
        SetbackKind::Dislike => text::dislike_failed(),
        SetbackKind::UndoDislike => common::not_undone(),
    };
    Toast::new(title)
        .description(if setback.error.kind == ErrorKind::NotFound {
            common::nothing_to_roam().into()
        } else {
            words::trouble(&setback.error)
        })
        .tone(ToastTone::Error)
}

/// Whether the timer has stopped it, and not the user the timer.
fn is_time_up(before: &Snapshot, now: &Snapshot) -> bool {
    match before.timer {
        Some(_) if now.timer.is_some() => false,
        Some(Timer::At(at)) => at <= Instant::now(),
        Some(Timer::TrackEnd) => is_moving(&before.state) && now.state == PlayState::Paused,
        None => false,
    }
}

/// Why songs cannot be recommended from the ones the user likes.
pub fn no_heartbeat(cx: &gpui::App) -> Option<&'static str> {
    let services = services(cx);
    let library = services.library.read(cx);
    if library.user().is_none() {
        Some(common::needs_account())
    } else if services.network.read(cx).is_offline() {
        Some(text::needs_network())
    } else if library.liked().next().is_none() {
        Some(text::needs_likes())
    } else {
        None
    }
}

impl Playback {
    pub fn new(engine: &Engine) -> Self {
        Self::with(engine.player().snapshot())
    }

    /// Looks as if a song played that is `at` this place now, without a player.
    /// Whoever wants to see it move has to draw it again.
    pub fn pretend(queue: Queue, song: Arc<Song>, at: Duration) -> Self {
        let now = Instant::now();
        let snapshot = Snapshot {
            state: PlayState::Playing,
            queue: Arc::new(queue),
            stream: None,
            setback: None,
            settings: lapis_player::Settings::default(),
            devices: Arc::default(),
            output: None,
            speed: 1.,
            timer: None,
        };
        Self {
            pretends: Some(Pretended {
                since: now.checked_sub(at).unwrap_or(now),
                length: song.duration,
            }),
            details: Details::Song(song),
            ..Self::with(snapshot)
        }
    }

    fn with(snapshot: Snapshot) -> Self {
        Self {
            snapshot,
            details: Details::None,
            is_new: false,
            spot: None,
            resumed: None,
            said: None,
            placed: None,
            chosen: None,
            looking: Task::ready(()),
            ticking: Task::ready(()),
            choosing: Task::ready(()),
            pretends: None,
        }
    }

    /// Begins with what the player has been given, once the services are there.
    pub fn start(&mut self, cx: &mut Context<Self>) {
        self.look_up(cx);
        let songs = services(cx).songs.clone();
        cx.observe(&songs, |this, songs, cx| {
            let song = this.current().and_then(|id| songs.read(cx).shown(id));
            if let Some(song) = song.filter(|song| this.song() != Some(song)) {
                this.details = Details::Song(song);
                cx.emit(Turned);
                cx.notify();
            }
        })
        .detach();
        self.follow(cx);
    }

    /// Looks at the player again. To be called when that tells of a change.
    pub fn follow(&mut self, cx: &mut Context<Self>) {
        let now = services(cx).engine.player().snapshot();
        if now == self.snapshot {
            return self.see_spot(cx);
        }
        let before = std::mem::replace(&mut self.snapshot, now);
        let now = &self.snapshot;
        if let Some(latest) = &now.setback
            && now.setback != before.setback
        {
            if latest.kind == SetbackKind::Roam && now.queue.is_roaming() {
                toast(cx, no_next(&latest.error, |player| player.next()));
            } else if latest.kind != SetbackKind::Roam || roaming::failed(latest.error.clone(), cx)
            {
                toast(cx, setback(latest));
            }
            if latest.kind == SetbackKind::Heartbeat && self.chosen.take().is_some() {
                services(cx).engine.player().set_mode(PlayMode::LoopAll);
            }
        }
        if self.chosen == Some(now.queue.mode()) {
            self.chosen = None;
        }
        if let PlayState::Failed(error) = &now.state
            && !matches!(before.state, PlayState::Failed(_))
            && now.queue.is_roaming()
            && now.queue.upcoming().next().is_none()
        {
            toast(cx, no_next(error, |player| player.resume()));
        }
        match &now.state {
            PlayState::Failed(error) if error.kind == ErrorKind::Offline => {
                services(cx).engine.heard(error);
            }
            _ => {}
        }
        if is_time_up(&before, now) {
            let stopped = Toast::new(text::time_up());
            toast(cx, stopped.icon(IconName::Timer));
        }
        let track = |snapshot: &Snapshot| snapshot.queue.current().map(|entry| entry.track);
        let is_other = track(now) != track(&before);
        let (moves, moved) = (is_moving(&now.state), is_moving(&before.state));
        let turned = is_other || moves != moved;
        let is_elsewhere =
            now.queue.source() != before.queue.source() || now.queue.roam() != before.queue.roam();
        if (now.state == PlayState::Playing) != (before.state == PlayState::Playing) {
            self.tick(cx);
        }
        if is_other {
            if let Some(said) = self.said.take() {
                said.withdraw(cx);
            }
            if let Some(spot) = self.spot.take() {
                let engine = &services(cx).engine;
                engine.leave_episode(&spot, self.resumed);
            }
            self.is_new = true;
            self.look_up(cx);
        } else {
            self.see_spot(cx);
            if let Some(spot) = &self.spot
                && moved
                && !moves
            {
                services(cx).engine.keep_episode(spot);
            }
        }
        if moves
            && turned
            && let Some(track @ Track::Episode(_)) = self.track()
        {
            // Should it be repeated, that is from its beginning.
            services(cx).engine.player().set_start(track, None);
        }
        if moves && std::mem::take(&mut self.is_new) {
            self.begin(cx);
        }
        if turned || is_elsewhere {
            cx.emit(Turned);
        }
        cx.notify();
    }

    /// Another track begins to play. An episode says so if that is not at its
    /// beginning.
    fn begin(&mut self, cx: &mut Context<Self>) {
        // It may be left again before the first second is over.
        self.see_spot(cx);
        let placed = self.placed.take();
        self.resumed = None;
        let Some(track @ Track::Episode(id)) = self.track() else {
            return;
        };
        let at = services(cx).engine.player().position().at;
        if at < EpisodeProgress::BEGUN {
            return;
        }
        self.resumed = Some(at);
        // Its page shows where it is.
        if placed == Some(track) || navigator::is_at(Route::Episode(id), cx) {
            return;
        }
        let resumed = Toast::new(text::resumed(format::clock(at)));
        let again = move |_: &mut gpui::Window, cx: &mut App| {
            let services = services(cx);
            if services.playback.read(cx).track() == Some(track) {
                services.engine.player().seek(Duration::ZERO);
            }
        };
        self.said = Some(show_toast(
            cx,
            resumed
                .icon(IconName::History)
                .action(text::resumed_again(), again),
        ));
    }

    /// The next track to begin is one the user has chosen a place in.
    pub fn place(&mut self, track: Track) {
        self.placed = Some(track);
    }

    /// Remembers where the current episode is, for when it is no longer that.
    fn see_spot(&mut self, cx: &App) {
        let spot = services(cx).engine.episode_spot();
        // The player may be further than what was heard of it.
        let is_ours = |spot: &EpisodeSpot| self.track() == Some(Track::Episode(spot.episode));
        if let Some(spot) = spot.filter(is_ours) {
            self.spot = Some(spot);
        }
    }

    /// Notifies whenever another second of the track begins.
    fn tick(&mut self, cx: &mut Context<Self>) {
        self.ticking = if self.snapshot.state == PlayState::Playing {
            cx.spawn(async move |this, cx| {
                for second in 1_u32.. {
                    let Ok(at) = this.read_with(cx, |this, cx| this.position(cx).at) else {
                        return;
                    };
                    let rest =
                        Duration::from_secs(1) - Duration::from_nanos(at.subsec_nanos().into());
                    cx.background_executor().timer(rest).await;
                    let told = this.update(cx, |this, cx| {
                        this.see_spot(cx);
                        if second.is_multiple_of(KEEP_EVERY) {
                            services(cx).engine.keep_position();
                        }
                        cx.notify();
                    });
                    if told.is_err() {
                        return;
                    }
                }
            })
        } else {
            Task::ready(())
        };
    }

    /// Finds out what the current track is called.
    pub fn look_up(&mut self, cx: &mut Context<Self>) {
        self.looking = Task::ready(());
        let track = self.track();
        let is_same_kind = match track {
            Some(Track::Song(_)) => matches!(self.details, Details::Song(_)),
            Some(Track::Episode(_)) => matches!(self.details, Details::Episode { .. }),
            Some(Track::File(_)) | None => false,
        };
        if !is_same_kind {
            self.details = Details::None;
        }
        match track {
            Some(Track::Song(id)) => self.look_up_song(id, cx),
            Some(Track::Episode(id)) => self.look_up_episode(id, cx),
            Some(Track::File(id)) => {
                let song = services(cx).engine.local_song(id);
                self.details = song.map(Arc::new).into();
            }
            None => {}
        }
    }

    fn look_up_episode(&mut self, id: EpisodeId, cx: &mut Context<Self>) {
        let services = services(cx);
        let downloads = services.engine.downloads().state();
        let own = downloads.file_of(Track::Episode(id));
        let own = own.and_then(|file| match &*file.item {
            Item::Episode(episode) => Some(Arc::new(episode.clone())),
            Item::Song(_) | Item::Cloud(_) => None,
        });
        if let Some(own) = own {
            return self.set_episode(own, cx);
        }
        let episode = services.ask(|it| it.episode(id));
        let profile = services.engine.profile();
        let kept = profile.cached_episodes(vec![id]);
        self.looking = cx.spawn(async move |this, cx| {
            let kept = kept.await.unwrap_or_default().into_iter().next();
            let is_kept = kept.is_some();
            if let Some(kept) = kept {
                let _ = this.update(cx, |this, cx| {
                    this.set_episode(Arc::new(kept.value), cx);
                    cx.emit(Turned);
                    cx.notify();
                });
            }
            let episode = episode.await;
            let _ = this.update(cx, |this, cx| {
                match episode {
                    Ok(episode) => {
                        drop(profile.cache_episodes(vec![episode.clone()]));
                        this.set_episode(Arc::new(episode), cx);
                    }
                    Err(_) if is_kept => return,
                    Err(_) => this.details = Details::Lost,
                }
                cx.emit(Turned);
                cx.notify();
            });
        });
    }

    fn look_up_song(&mut self, id: SongId, cx: &mut Context<Self>) {
        let everything = services(cx);
        let engine = &everything.engine;
        if let Some(song) = everything.songs.read(cx).song(id).cloned() {
            // For the next start, which may be without the network.
            drop(engine.profile().cache_songs(vec![(*song).clone()]));
            self.details = Details::Song(song);
            return;
        }
        let downloads = engine.downloads().state();
        let own = downloads
            .file_of(Track::Song(id))
            .and_then(|file| match &*file.item {
                Item::Song(song) => Some(song.clone()),
                Item::Cloud(file) => Some(file.song.clone()),
                Item::Episode(_) => None,
            });
        let own = own.or_else(|| engine.player().picked_song(id));
        let kept = engine.profile().cached_songs(vec![id]);
        let songs = everything.songs.clone();
        self.looking = cx.spawn(async move |this, cx| {
            let known = match own {
                Some(song) => Some(song),
                None => {
                    let kept = kept.await.unwrap_or_default().into_iter().next();
                    kept.map(|song| song.value)
                }
            };
            // What is known here says nothing about whether it still plays, so
            // the service is asked in any case.
            let _ = this.update(cx, |this, cx| {
                this.details = known.map(Arc::new).into();
                cx.emit(Turned);
                cx.notify();
            });
            let song = songs.update(cx, |songs, cx| songs.load(id, cx)).await;
            let Some(song) = song else {
                // The songs tell when they know it after all.
                songs.update(cx, |songs, cx| songs.want(std::iter::once(id), cx));
                return;
            };
            // It is taken over from there like all others.
            cx.update(|cx| {
                let profile = services(cx).engine.profile();
                drop(profile.cache_songs(vec![(*song).clone()]));
            });
        });
    }

    fn set_episode(&mut self, episode: Arc<Episode>, cx: &mut Context<Self>) {
        let known = services(cx).episodes.clone();
        known.update(cx, |known, cx| known.add([episode.clone()], cx));
        self.details = Details::Episode {
            chapters: Chapters::of(&episode),
            episode,
        };
    }

    /// The parts of the current episode.
    pub fn chapters(&self) -> Option<&Chapters> {
        // While the next one is on its way the old one is still there.
        match &self.details {
            Details::Episode { episode, chapters }
                if self.track() == Some(Track::Episode(episode.id)) =>
            {
                Some(chapters)
            }
            _ => None,
        }
    }

    /// The current episode could not be loaded.
    pub fn has_lost_episode(&self) -> bool {
        matches!(self.details, Details::Lost)
    }

    /// The current song, also of one from this machine.
    pub fn song(&self) -> Option<&Arc<Song>> {
        match &self.details {
            Details::Song(song) => Some(song),
            _ => None,
        }
    }

    /// The same, but not while the details are still those of the song before.
    pub fn own_song(&self) -> Option<&Arc<Song>> {
        self.song().filter(|song| match self.track() {
            Some(Track::Song(id)) => song.id == id,
            _ => true,
        })
    }

    /// The current episode of a podcast.
    pub fn episode(&self) -> Option<&Arc<Episode>> {
        match &self.details {
            Details::Episode { episode, .. } => Some(episode),
            _ => None,
        }
    }

    pub fn track(&self) -> Option<Track> {
        self.snapshot.queue.current().map(|entry| entry.track)
    }

    /// Whether an episode of a podcast plays, also before its details are there.
    pub fn is_episode(&self) -> bool {
        matches!(self.track(), Some(Track::Episode(_)))
    }

    /// What the button for the modes shows: also one that is still to come.
    pub fn mode(&self) -> PlayMode {
        self.chosen.unwrap_or_else(|| self.snapshot.queue.mode())
    }

    /// The one after the current mode, without one that cannot be used now.
    pub fn next_mode(&self, cx: &gpui::App) -> PlayMode {
        let mode = self.mode();
        let modes = PlayMode::ALL;
        let at = modes.iter().position(|&other| other == mode).unwrap_or(0);
        let next = modes[(at + 1) % modes.len()];
        if next == PlayMode::Heartbeat && no_heartbeat(cx).is_some() {
            modes[0]
        } else {
            next
        }
    }

    /// Goes on in this mode.
    pub fn choose_mode(&mut self, mode: PlayMode, cx: &mut Context<Self>) {
        self.choose_mode_after(Duration::ZERO, mode, cx);
    }

    /// Goes on in the one after the current mode. The one with recommendations
    /// waits a moment for the user to go past it.
    pub fn turn_mode(&mut self, cx: &mut Context<Self>) -> PlayMode {
        let next = self.next_mode(cx);
        self.choose_mode_after(HEART_WAITS, next, cx);
        next
    }

    fn choose_mode_after(&mut self, wait: Duration, mode: PlayMode, cx: &mut Context<Self>) {
        cx.notify();
        if mode != PlayMode::Heartbeat {
            self.choosing = Task::ready(());
            self.chosen = None;
            services(cx).engine.player().set_mode(mode);
            return;
        }
        if self.mode() == PlayMode::Heartbeat {
            return;
        }
        self.chosen = Some(mode);
        self.choosing = cx.spawn(async move |this, cx| {
            if !wait.is_zero() {
                cx.background_executor().timer(wait).await;
            }
            let _ = this.update(cx, |this, cx| {
                let services = services(cx);
                let songs = services.songs.read(cx);
                let liked: Vec<_> = (services.library.read(cx).liked())
                    .map(|id| songs.candidate(id))
                    .collect();
                if !services.engine.player().start_heartbeat(liked) {
                    this.choose_mode(PlayMode::LoopAll, cx);
                }
            });
        });
    }

    /// The song that plays, or is to play.
    pub fn current(&self) -> Option<SongId> {
        match self.snapshot.queue.current()?.track {
            Track::Song(id) => Some(id),
            Track::Episode(_) | Track::File(_) => None,
        }
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    /// Whether it is on its way through a song, or about to be.
    pub fn is_playing(&self) -> bool {
        is_moving(&self.snapshot.state)
    }

    /// Whether this is what plays, and `true` while it is not paused.
    pub fn plays(&self, track: Track) -> Option<bool> {
        (self.track() == Some(track)).then(|| self.is_playing())
    }

    /// The same for anything that comes from there.
    pub fn plays_from(&self, origin: Origin) -> Option<bool> {
        let source = self.snapshot.queue.source()?;
        (source.origin == origin).then(|| self.is_playing())
    }

    /// The same for a list. What was searched for, for example, is only
    /// told apart by its name.
    pub fn plays_list(&self, list: &Source) -> Option<bool> {
        let is_told_apart = matches!(list.origin, Origin::Search | Origin::Other);
        let source = self.snapshot.queue.source()?;
        self.plays_from(list.origin)
            .filter(|_| !is_told_apart || source.name == list.name)
    }

    /// At this moment.
    pub fn position(&self, cx: &gpui::App) -> Position {
        let Some(Pretended { since, length }) = self.pretends else {
            return services(cx).engine.player().position();
        };
        let at = since.elapsed().as_secs_f32() % length.as_secs_f32();
        Position {
            at: Duration::from_secs_f32(at),
            length: Some(length),
            buffered: Duration::ZERO..length,
        }
    }

    /// How long the song or the episode is.
    pub fn length(&self, cx: &gpui::App) -> Option<Duration> {
        let length = self.position(cx).length;
        length.or_else(|| crate::playing::now::Now::get(cx).map(|now| now.length))
    }

    /// Pauses, or goes on. After a failure the song is tried again.
    pub fn toggle(&self, cx: &gpui::App) {
        let player = services(cx).engine.player();
        if self.is_playing() {
            player.pause();
        } else {
            player.resume();
        }
    }

    /// Plays a list from one of its tracks on, or as a whole. Says why if that
    /// cannot be.
    pub fn play_list(
        &self,
        list: Vec<Candidate>,
        start: Option<usize>,
        source: Source,
        cx: &mut Context<Self>,
    ) {
        if let Err(why) = services(cx).engine.player().play(list, start, source) {
            let words = match (why, start) {
                // What is wrong with the first says little about the rest.
                (Refused::Blocked(_), None) => text::nothing_playable(),
                _ => words::refused(why),
            };
            toast(cx, Toast::new(words));
        }
    }
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use gpui::{App, TestAppContext};
    use lapis_fixtures::Scene as Situation;
    use lapis_model::PodcastId;

    use super::*;
    use crate::made_up::{self, until};

    fn play(track: Track, cx: &mut TestAppContext) {
        let source = Source {
            origin: Origin::Other,
            name: "list".into(),
            scene: Scene::Elsewhere,
        };
        let track = Candidate {
            track,
            play: None,
            podcast: matches!(track, Track::Episode(_)).then_some(PodcastId(1)),
        };
        let playback = cx.read(|cx| services(cx).playback.clone());
        playback.update(cx, |playback, cx| {
            playback.play_list(vec![track], Some(0), source, cx);
        });
    }

    #[gpui::test]
    fn an_episode_that_is_only_passed_keeps_its_place(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let playback = cx.read(|cx| services(cx).playback.clone());
        let at = |cx: &App| services(cx).engine.player().position().at;
        let [left, other] = [10_126, 10_127].map(|id| Track::Episode(EpisodeId(id)));
        let place = Duration::from_secs(90);
        cx.read(|cx| services(cx).engine.player().set_start(left, Some(place)));
        for _ in 0..2 {
            play(left, cx);
            until(cx, "the episode", |cx| {
                playback.read(cx).track() == Some(left)
            });
            assert!(cx.read(at) >= place);
            play(other, cx);
            until(cx, "another one", |cx| {
                playback.read(cx).track() == Some(other)
            });
        }
    }

    #[gpui::test]
    fn details_of_one_kind_do_not_outlast_a_track_of_another(cx: &mut TestAppContext) {
        let world = made_up::start(cx);
        let playback = cx.read(|cx| services(cx).playback.clone());
        let song = |cx: &App| playback.read(cx).song().map(|song| song.id);
        let (first, second) = (SongId(100_001), SongId(100_002));

        play(Track::Song(first), cx);
        until(cx, "the first song", |cx| song(cx) == Some(first));

        world.backend.set_scene(Situation::Offline);
        let episode = Track::Episode(EpisodeId(1));
        play(episode, cx);
        until(cx, "an episode", |cx| {
            playback.read(cx).track() == Some(episode)
        });
        assert_eq!(cx.read(song), None);
        until(cx, "that it is lost", |cx| {
            playback.read(cx).has_lost_episode()
        });

        world.backend.set_scene(Situation::Usual);
        play(Track::Song(second), cx);
        until(cx, "the second song", |cx| song(cx) == Some(second));
        assert!(!cx.read(|cx| playback.read(cx).has_lost_episode()));
    }

    #[gpui::test]
    fn an_episode_moved_while_paused_is_left_there(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let playback = cx.read(|cx| services(cx).playback.clone());
        let episode = EpisodeId(10_127);
        play(Track::Episode(episode), cx);
        until(cx, "the episode", |cx| {
            playback.read(cx).is_playing() && playback.read(cx).position(cx).length.is_some()
        });

        cx.read(|cx| services(cx).engine.player().pause());
        until(cx, "a pause", |cx| !playback.read(cx).is_playing());
        let place = Duration::from_secs(90);
        cx.read(|cx| services(cx).engine.player().seek(place));
        until(cx, "the place", |cx| {
            let spot = playback.read(cx).spot;
            spot.is_some_and(|spot| spot.at >= place)
        });
    }
}
