//! What plays, for the interface.

use std::{sync::Arc, time::Duration, time::Instant};

use gpui::{App, Context, EventEmitter, Task};
use lapis_files::Item;
use lapis_model::{
    Episode, Error, ErrorKind, Origin, PlayMode, PlayState, Playlist, PlaylistKind,
    PlaylistSummary, Quality, Scene, Song, SongId, Track,
};
use lapis_player::{
    Player, Position, Setback, SetbackKind, Snapshot, Timer,
    queue::{Candidate, Refused, Source},
};
use lapis_store::EpisodeProgress;
use lapis_ui::{IconName, ShownToast, Toast, ToastTone, format, show_toast, toast};

use crate::{
    engine::{Engine, EpisodeSpot},
    introduction::Chapters,
    navigator, network, roaming,
    route::Route,
    services::services,
    words,
};

/// In the order the button goes through them.
pub const MODES: [PlayMode; 5] = [
    PlayMode::Sequence,
    PlayMode::LoopAll,
    PlayMode::LoopOne,
    PlayMode::Shuffle,
    PlayMode::Heartbeat,
];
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

/// Another song, or it plays instead of being paused. What rests on it need
/// not follow every second that passes.
pub struct Turned;

/// Follows the player: it notifies when anything about it changes, and once a
/// second while something plays. What the player is to do goes to the player
/// itself, or through [`play`](Self::play) for a list.
pub struct Playback {
    snapshot: Snapshot,
    /// The current one, or the one before until its details are there.
    song: Option<Arc<Song>>,
    /// The same for a podcast. One of the two is there at most.
    episode: Option<Arc<Episode>>,
    /// The parts of that.
    chapters: Option<Chapters>,
    /// Another track is there that has not begun to play yet.
    is_new: bool,
    /// Where the current episode was last seen, and from where it went on.
    spot: Option<EpisodeSpot>,
    resumed: Option<Duration>,
    /// The message about that.
    said: Option<ShownToast>,
    /// The user has said where this one is to begin.
    placed: Option<Track>,
    lost: bool,
    /// The mode the user chose, until the player has it.
    chosen: Option<PlayMode>,
    looking: Task<()>,
    ticking: Task<()>,
    choosing: Task<()>,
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
    Toast::new("下一首没能加载出来")
        .description(words::trouble(error))
        .tone(ToastTone::Error)
        .action("重试", move |_, cx| again(services(cx).engine.player()))
}

fn setback(setback: &Setback) -> Toast {
    let title = match setback.kind {
        SetbackKind::Heartbeat => {
            return Toast::new("心动模式没能开启，先用列表循环").tone(ToastTone::Error);
        }
        SetbackKind::Roam => "没能开始漫游",
        SetbackKind::Dislike => "没能告诉服务器你不喜欢这首歌",
    };
    Toast::new(title)
        .description(if setback.error.kind == ErrorKind::NotFound {
            "暂时没有可以漫游的歌".into()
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
        Some("登录后可用")
    } else if services.network.read(cx).is_offline() {
        Some("离线时不可用")
    } else if library.liked().next().is_none() {
        Some("先喜欢几首歌")
    } else {
        None
    }
}

impl Playback {
    pub fn new(engine: &Engine) -> Self {
        Self {
            snapshot: engine.player().snapshot(),
            song: None,
            episode: None,
            chapters: None,
            is_new: false,
            spot: None,
            resumed: None,
            said: None,
            placed: None,
            lost: false,
            chosen: None,
            looking: Task::ready(()),
            ticking: Task::ready(()),
            choosing: Task::ready(()),
        }
    }

    /// Begins with what the player has been given, once the services are there.
    pub fn start(&mut self, cx: &mut Context<Self>) {
        self.look_up(cx);
        let songs = services(cx).songs.clone();
        cx.observe(&songs, |this, songs, cx| {
            let song = this.current().and_then(|id| songs.read(cx).song(id));
            if let Some(song) = song.filter(|&song| this.song.as_ref() != Some(song)) {
                this.song = Some(song.clone());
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
            return;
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
                network::heard::<()>(&Err(error.clone()), cx);
            }
            _ => {}
        }
        if is_time_up(&before, now) {
            let stopped = Toast::new("时间到了，已停止播放");
            toast(cx, stopped.icon(IconName::Timer));
        }
        let track = |snapshot: &Snapshot| snapshot.queue.current().map(|entry| entry.track);
        let is_other = track(now) != track(&before);
        let (moves, moved) = (is_moving(&now.state), is_moving(&before.state));
        let turned = is_other || moves != moved;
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
        } else if moved && !moves {
            self.see_spot(cx);
            if let Some(spot) = &self.spot {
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
        if turned {
            cx.emit(Turned);
        }
        cx.notify();
    }

    /// Another track begins to play. An episode says so if that is not at its
    /// beginning.
    fn begin(&mut self, cx: &mut Context<Self>) {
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
        let resumed = Toast::new(format!("从 {} 接着听", format::clock(at)));
        let again = move |_: &mut gpui::Window, cx: &mut App| {
            let services = services(cx);
            if services.playback.read(cx).track() == Some(track) {
                services.engine.player().seek(Duration::ZERO);
            }
        };
        self.said = Some(show_toast(
            cx,
            resumed.icon(IconName::History).action("从头播放", again),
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

    /// Finds out what the current song is called.
    pub fn look_up(&mut self, cx: &mut Context<Self>) {
        self.looking = Task::ready(());
        self.lost = false;
        let track = self.snapshot.queue.current().map(|entry| entry.track);
        let everything = services(cx);
        let engine = &everything.engine;
        if !matches!(track, Some(Track::Episode(_))) {
            self.set_episode(None);
        }
        let (track, id) = match track {
            Some(track @ Track::Song(id)) => (track, id),
            Some(Track::File(id)) => {
                self.song = engine.local_song(id).map(Arc::new);
                return;
            }
            Some(track @ Track::Episode(id)) => {
                self.song = None;
                let state = engine.downloads().state();
                let own = state.file_of(track).and_then(|file| match &*file.item {
                    Item::Episode(episode) => Some(Arc::new(episode.clone())),
                    Item::Song(_) | Item::Cloud(_) => None,
                });
                if own.is_some() {
                    self.set_episode(own);
                    return;
                }
                let episode = everything.backend().episode(id);
                self.looking = cx.spawn(async move |this, cx| {
                    let episode = episode.await;
                    let _ = this.update(cx, |this, cx| {
                        network::heard(&episode, cx);
                        this.lost = episode.is_err();
                        this.set_episode(episode.ok().map(Arc::new));
                        cx.emit(Turned);
                        cx.notify();
                    });
                });
                return;
            }
            None => {
                self.song = None;
                return;
            }
        };
        if let Some(song) = everything.songs.read(cx).song(id).cloned() {
            // For the next start, which may be without the network.
            drop(engine.profile().cache_songs(vec![(*song).clone()]));
            self.song = Some(song);
            return;
        }
        let downloads = engine.downloads().state();
        let own = downloads.file_of(track).and_then(|file| match &*file.item {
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
                None => kept.await.ok().and_then(|songs| songs.into_iter().next()),
            };
            // What is known here says nothing about whether it still plays, so
            // the service is asked in any case.
            let _ = this.update(cx, |this, cx| {
                this.song = known.map(Arc::new);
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

    fn set_episode(&mut self, episode: Option<Arc<Episode>>) {
        self.chapters = episode.as_deref().map(Chapters::of);
        self.episode = episode;
    }

    /// The parts of the current episode.
    pub fn chapters(&self) -> Option<&Chapters> {
        // While the next one is on its way the old one is still there.
        let is_it = self.episode.as_ref().map(|it| Track::Episode(it.id)) == self.track();
        self.chapters.as_ref().filter(|_| is_it)
    }

    /// The current episode could not be loaded.
    pub fn has_lost_episode(&self) -> bool {
        self.lost
    }

    /// The current song, also of one from this machine.
    pub fn song(&self) -> Option<&Arc<Song>> {
        self.song.as_ref()
    }

    /// The current episode of a podcast.
    pub fn episode(&self) -> Option<&Arc<Episode>> {
        self.episode.as_ref()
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
        let at = MODES.iter().position(|&other| other == mode).unwrap_or(0);
        let next = MODES[(at + 1) % MODES.len()];
        if next == PlayMode::Heartbeat && no_heartbeat(cx).is_some() {
            MODES[0]
        } else {
            next
        }
    }

    /// Goes on in this mode. The one with recommendations waits a moment for
    /// the user to go past it, unless that is `at_once`.
    pub fn choose_mode(&mut self, mode: PlayMode, at_once: bool, cx: &mut Context<Self>) {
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
            if !at_once {
                cx.background_executor().timer(HEART_WAITS).await;
            }
            let _ = this.update(cx, |this, cx| {
                let services = services(cx);
                let songs = services.songs.read(cx);
                let liked: Vec<_> = (services.library.read(cx).liked())
                    .map(|id| songs.candidate(id))
                    .collect();
                if !services.engine.player().start_heartbeat(liked) {
                    this.choose_mode(PlayMode::LoopAll, true, cx);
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

    /// Whether the queue was started from this list.
    pub fn is_from(&self, origin: Origin) -> bool {
        let source = self.snapshot.queue.source();
        source.is_some_and(|source| source.origin == origin)
    }

    /// The same for one of several that are from the same place, like an album
    /// in the music library of this machine.
    pub fn is_from_list(&self, list: &Source) -> bool {
        let source = self.snapshot.queue.source();
        source.is_some_and(|source| {
            let is_told_apart =
                matches!(list.origin, Origin::Local | Origin::Search | Origin::Other);
            source.origin == list.origin && (!is_told_apart || source.name == list.name)
        })
    }

    /// At this moment.
    pub fn position(&self, cx: &gpui::App) -> Position {
        services(cx).engine.player().position()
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

    /// Plays a list from one of its songs on, or as a whole. Says why if that
    /// cannot be.
    pub fn play(
        &self,
        songs: impl IntoIterator<Item = SongId>,
        start: Option<usize>,
        source: Source,
        cx: &mut Context<Self>,
    ) {
        let known = services(cx).songs.read(cx);
        let list = songs.into_iter().map(|id| known.candidate(id)).collect();
        self.play_list(list, start, source, cx);
    }

    /// The same with songs that may be files on this machine.
    pub fn play_list(
        &self,
        list: Vec<Candidate>,
        start: Option<usize>,
        source: Source,
        cx: &mut Context<Self>,
    ) {
        let services = services(cx);
        let origin = source.origin;
        if let Err(why) = services.engine.player().play(list, start, source) {
            let words = match (why, start) {
                // What is wrong with the first says little about the rest.
                (Refused::Blocked(_), None) => "这里没有能播放的歌",
                _ => words::refused(why),
            };
            return toast(cx, Toast::new(words));
        }
        if let Origin::Playlist(id) = origin {
            let counted = services.backend().count_playlist_play(id);
            cx.background_executor()
                .spawn(async move {
                    if let Err(error) = counted.await {
                        log::debug!("a play was not counted: {error}");
                    }
                })
                .detach();
        }
    }

    /// Plays a whole playlist that was just loaded.
    pub fn play_playlist(&self, playlist: Playlist, cx: &mut Context<Self>) {
        let songs = services(cx).songs.clone();
        songs.update(cx, |songs, cx| songs.add(playlist.songs, cx));
        let ids = playlist.entries.iter().map(|entry| entry.song);
        self.play(ids, None, source(&playlist.summary), cx);
    }
}
