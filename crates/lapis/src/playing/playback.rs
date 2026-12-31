//! The playback state, as the interface sees it.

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

/// Sorted by the membership they require, lowest first.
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
/// How often the playback position is saved, in seconds.
const KEEP_EVERY: u32 = 5;
/// The delay before heartbeat mode starts when the user cycles through the
/// modes, so that passing over it does not request songs from the service.
const HEART_WAITS: Duration = Duration::from_millis(600);

/// The details of a track.
enum Details {
    None,
    Song(Arc<Song>),
    Episode {
        episode: Arc<Episode>,
        chapters: Chapters,
    },
    /// The track is an episode whose details could not be loaded.
    Lost,
}

impl From<Option<Arc<Song>>> for Details {
    fn from(song: Option<Arc<Song>>) -> Self {
        song.map_or(Self::None, Self::Song)
    }
}

/// Emitted when the track, its details, its source, the roaming state or the
/// program that the music is lowered or paused for changes, and when playback
/// starts or stops. Views that do not show the position can use this instead of
/// the notification every second.
pub struct Turned;

/// Follows the player. Notifies when anything about it changes, and once a
/// second during playback. To control playback, call the player directly, or
/// [`play_list`](Self::play_list) for a list.
pub struct Playback {
    snapshot: Snapshot,
    /// Keeps the details of the previous track, if it was of the same kind,
    /// until those of the current one are known.
    details: Details,
    /// The track has changed, and the new one has not started to play yet.
    is_new: bool,
    /// The last known position in the current episode, and where it resumed.
    spot: Option<EpisodeSpot>,
    resumed: Option<Duration>,
    /// The toast about resuming.
    said: Option<ShownToast>,
    /// The track whose start position the user chose.
    placed: Option<Track>,
    /// The mode the user chose, until the player has switched to it.
    chosen: Option<PlayMode>,
    looking: Task<()>,
    ticking: Task<()>,
    choosing: Task<()>,
    /// Set if playback is only simulated. The song then repeats forever.
    pretends: Option<Pretended>,
}

/// The start time and length of a simulated song.
#[derive(Clone, Copy)]
struct Pretended {
    since: Instant,
    length: Duration,
}

impl EventEmitter<Turned> for Playback {}

/// The queue source for a playlist.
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

/// Whether a track is playing or loading.
fn is_moving(state: &PlayState) -> bool {
    matches!(state, PlayState::Playing | PlayState::Loading)
}

/// The message for when roaming has no next song because it failed to load.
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

/// Whether the timer stopped playback, as opposed to the user canceling the
/// timer.
fn is_time_up(before: &Snapshot, now: &Snapshot) -> bool {
    match before.timer {
        Some(_) if now.timer.is_some() => false,
        Some(Timer::At(at)) => at <= Instant::now(),
        Some(Timer::TrackEnd | Timer::ChapterEnd) => {
            is_moving(&before.state) && now.state == PlayState::Paused
        }
        None => false,
    }
}

/// Why heartbeat mode is not available, if it is not.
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

    /// Simulates playback of a song, currently at `at`, without a player. Does
    /// not notify as the position moves, so the caller has to redraw.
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
            makes_way_for: None,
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

    /// Loads the player's current state. Call this once the services exist.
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

    /// Updates from the player. Call this when the player reports a change.
    pub fn follow(&mut self, cx: &mut Context<Self>) {
        let now = services(cx).engine.player().snapshot();
        if now == self.snapshot {
            self.see_spot(cx);
            // The user has seeked, which also moves a paused track.
            return cx.notify();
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
        let makes_way = now.makes_way_for != before.makes_way_for;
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
            // If the episode is repeated, it starts from the beginning.
            services(cx).engine.player().set_start(track, None);
        }
        if moves && std::mem::take(&mut self.is_new) {
            self.begin(cx);
        }
        if turned || is_elsewhere || makes_way {
            cx.emit(Turned);
        }
        cx.notify();
    }

    /// Called when a new track starts to play. Shows a message if an episode
    /// resumes from a later position.
    fn begin(&mut self, cx: &mut Context<Self>) {
        // The track can change again before the first second is over.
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
        // The page of the episode already shows the position.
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

    /// Marks the next track as one whose start position the user chose.
    pub fn place(&mut self, track: Track) {
        self.placed = Some(track);
    }

    /// Remembers the position in the current episode, for when the track
    /// changes.
    fn see_spot(&mut self, cx: &App) {
        let spot = services(cx).engine.episode_spot();
        // The player may already be at a later track than this snapshot.
        let is_ours = |spot: &EpisodeSpot| self.track() == Some(Track::Episode(spot.episode));
        if let Some(spot) = spot.filter(is_ours) {
            self.spot = Some(spot);
        }
    }

    /// Notifies at every full second of the track.
    fn tick(&mut self, cx: &mut Context<Self>) {
        self.ticking = if self.snapshot.state == PlayState::Playing {
            cx.spawn(async move |this, cx| {
                let (mut second, mut last) = (0_u32, None);
                loop {
                    let Ok(at) = this.read_with(cx, |this, cx| this.position(cx).at) else {
                        return;
                    };
                    if last.replace(at) == Some(at) {
                        // The track waits during a preview. The player reports
                        // when it continues.
                        cx.background_executor().timer(Duration::from_secs(1)).await;
                        continue;
                    }
                    second = second.wrapping_add(1);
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

    /// Loads the details of the current track.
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
                    Err(_) => this.lose_episode(id, cx),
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
            // For the next start, which may be offline.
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
            // Local details do not tell whether the song is still playable, so
            // the service is always asked.
            let _ = this.update(cx, |this, cx| {
                this.details = known.map(Arc::new).into();
                cx.emit(Turned);
                cx.notify();
            });
            let song = songs.update(cx, |songs, cx| songs.load(id, cx)).await;
            let Some(song) = song else {
                // `songs` notifies if the song can be loaded later.
                songs.update(cx, |songs, cx| songs.want(std::iter::once(id), cx));
                return;
            };
            // The observer in `start` updates the details.
            cx.update(|cx| {
                let profile = services(cx).engine.profile();
                drop(profile.cache_songs(vec![(*song).clone()]));
            });
        });
    }

    fn set_episode(&mut self, episode: Arc<Episode>, cx: &mut Context<Self>) {
        let known = services(cx).episodes.clone();
        known.update(cx, |known, cx| known.add([episode.clone()], cx));
        let chapters = Chapters::of(&episode);
        let starts = chapters.iter().map(|chapter| chapter.start).collect();
        let player = services(cx).engine.player();
        player.set_chapters(Track::Episode(episode.id), starts);
        self.details = Details::Episode { chapters, episode };
    }

    /// Called when the details of the current episode could not be loaded.
    fn lose_episode(&mut self, id: EpisodeId, cx: &App) {
        self.details = Details::Lost;
        let player = services(cx).engine.player();
        player.set_chapters(Track::Episode(id), Vec::new());
    }

    /// The chapters of the current episode.
    pub fn chapters(&self) -> Option<&Chapters> {
        // The previous episode is kept until the details of the next one load.
        match &self.details {
            Details::Episode { episode, chapters }
                if self.track() == Some(Track::Episode(episode.id)) =>
            {
                Some(chapters)
            }
            _ => None,
        }
    }

    /// Whether the details of the current episode could not be loaded.
    pub fn has_lost_episode(&self) -> bool {
        matches!(self.details, Details::Lost)
    }

    /// The current song, including local files. May still be the previous song
    /// while the details load.
    pub fn song(&self) -> Option<&Arc<Song>> {
        match &self.details {
            Details::Song(song) => Some(song),
            _ => None,
        }
    }

    /// Like [`song`](Self::song), but never the previous song.
    pub fn own_song(&self) -> Option<&Arc<Song>> {
        self.song().filter(|song| match self.track() {
            Some(Track::Song(id)) => song.id == id,
            _ => true,
        })
    }

    /// The current podcast episode.
    pub fn episode(&self) -> Option<&Arc<Episode>> {
        match &self.details {
            Details::Episode { episode, .. } => Some(episode),
            _ => None,
        }
    }

    pub fn track(&self) -> Option<Track> {
        self.snapshot.queue.current().map(|entry| entry.track)
    }

    /// Whether the current track is an episode, even before its details load.
    pub fn is_episode(&self) -> bool {
        matches!(self.track(), Some(Track::Episode(_)))
    }

    /// The mode shown on the mode button, which may not have started yet.
    pub fn mode(&self) -> PlayMode {
        self.chosen.unwrap_or_else(|| self.snapshot.queue.mode())
    }

    /// The mode after the current one, skipping heartbeat if it is unavailable.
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

    /// Switches to this mode.
    pub fn choose_mode(&mut self, mode: PlayMode, cx: &mut Context<Self>) {
        self.choose_mode_after(Duration::ZERO, mode, cx);
    }

    /// Switches to the next mode. Heartbeat mode only starts after a short delay,
    /// so that the user can skip past it.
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

    /// The current song, whether or not it is playing.
    pub fn current(&self) -> Option<SongId> {
        match self.snapshot.queue.current()?.track {
            Track::Song(id) => Some(id),
            Track::Episode(_) | Track::File(_) => None,
        }
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    /// Whether a track is playing or loading.
    pub fn is_playing(&self) -> bool {
        is_moving(&self.snapshot.state)
    }

    /// `None` if this is not the current track, otherwise whether it is playing.
    pub fn plays(&self, track: Track) -> Option<bool> {
        (self.track() == Some(track)).then(|| self.is_playing())
    }

    /// Like [`plays`](Self::plays), for anything started from `origin`.
    pub fn plays_from(&self, origin: Origin) -> Option<bool> {
        let source = self.snapshot.queue.source()?;
        (source.origin == origin).then(|| self.is_playing())
    }

    /// Like [`plays`](Self::plays), for a list.
    pub fn plays_list(&self, list: &Source) -> Option<bool> {
        let source = self.snapshot.queue.source()?;
        self.plays_from(list.origin)
            .filter(|_| !list.origin.is_shared() || source.name == list.name)
    }

    /// The exact current position.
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

    /// The length of the current track.
    pub fn length(&self, cx: &gpui::App) -> Option<Duration> {
        let length = self.position(cx).length;
        length.or_else(|| crate::playing::now::Now::get(cx).map(|now| now.length))
    }

    /// Pauses or resumes. After a failure, tries the track again.
    pub fn toggle(&self, cx: &gpui::App) {
        let player = services(cx).engine.player();
        if self.is_playing() {
            player.pause();
        } else {
            player.resume();
        }
    }

    /// Plays a list, starting from the track at `start` if given. Shows a
    /// message if that is not possible.
    pub fn play_list(
        &self,
        list: Vec<Candidate>,
        start: Option<usize>,
        source: Source,
        cx: &mut Context<Self>,
    ) {
        if let Err(why) = services(cx).engine.player().play(list, start, source) {
            let words = match (why, start) {
                // The reason for the first track says little about the others.
                (Refused::Blocked(_), None) => text::nothing_playable(),
                _ => words::refused(why),
            };
            toast(cx, Toast::new(words));
        }
    }
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use gpui::{App, TestAppContext};
    use lapis_model::PodcastId;

    use super::*;
    use crate::made_up::{self, until};

    #[gpui::test]
    fn an_episode_keeps_its_place_however_it_is_left(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let playback = cx.read(|cx| services(cx).playback.clone());
        let play = |id: u64, cx: &mut TestAppContext| {
            let source = Source {
                origin: Origin::Other,
                name: "list".into(),
                scene: Scene::Elsewhere,
            };
            let track = Track::Episode(EpisodeId(id));
            let episode = Candidate {
                track,
                play: None,
                podcast: Some(PodcastId(1)),
            };
            playback.update(cx, |playback, cx| {
                playback.play_list(vec![episode], Some(0), source, cx);
            });
            until(cx, "the episode", |cx| {
                playback.read(cx).track() == Some(track)
            });
        };
        let at = |cx: &App| services(cx).engine.player().position().at;
        let (left, other) = (10_126, 10_127);
        let place = Duration::from_secs(90);

        // Leaving the episode right away keeps its position.
        let track = Track::Episode(EpisodeId(left));
        cx.read(|cx| services(cx).engine.player().set_start(track, Some(place)));
        play(left, cx);
        assert!(cx.read(at) >= place);
        play(other, cx);
        // So does seeking to the start and leaving before anything was heard.
        play(left, cx);
        assert!(cx.read(at) >= place);
        until(cx, "a sound", |cx| playback.read(cx).resumed.is_some());
        cx.read(|cx| services(cx).engine.player().seek(Duration::ZERO));
        until(cx, "the beginning", |cx| {
            let spot = playback.read(cx).spot;
            spot.is_some_and(|spot| spot.at < EpisodeProgress::BEGUN)
        });
        play(other, cx);
        play(left, cx);
        assert!(cx.read(at) >= place);
        play(other, cx);

        // Seeking while paused is remembered too, and views are told about it.
        until(cx, "a sound", |cx| {
            playback.read(cx).is_playing() && playback.read(cx).position(cx).length.is_some()
        });
        cx.read(|cx| services(cx).engine.player().pause());
        until(cx, "a pause", |cx| !playback.read(cx).is_playing());
        cx.run_until_parked();
        let is_told = Rc::new(Cell::new(false));
        let told = is_told.clone();
        let _watching = cx.update(|cx| cx.observe(&playback, move |_, _| told.set(true)));
        cx.read(|cx| services(cx).engine.player().seek(place));
        until(cx, "the notification", |_| is_told.get());
        until(cx, "the place", |cx| {
            let spot = playback.read(cx).spot;
            spot.is_some_and(|spot| spot.at >= place)
        });
    }
}
