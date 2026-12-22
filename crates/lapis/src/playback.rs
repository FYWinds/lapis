//! What plays, for the interface.

use std::{sync::Arc, time::Duration};

use gpui::{Context, EventEmitter, Task};
use lapis_files::Item;
use lapis_model::{
    Origin, PlayMode, PlayState, Playlist, PlaylistKind, PlaylistSummary, Quality, Scene, Song,
    SongId, Track,
};
use lapis_player::{
    Position, Setback, SetbackKind, Snapshot,
    queue::{Candidate, Source},
};
use lapis_ui::{Toast, ToastTone, toast};

use crate::{engine::Engine, services::services, words};

/// The ones a player without recommendations can offer.
pub const MODES: [PlayMode; 4] = [
    PlayMode::Sequence,
    PlayMode::LoopAll,
    PlayMode::LoopOne,
    PlayMode::Shuffle,
];
pub const QUALITIES: [Quality; 5] = [
    Quality::Standard,
    Quality::Higher,
    Quality::ExHigh,
    Quality::Lossless,
    Quality::HiRes,
];
/// How often it is written down how far a song has come, in seconds.
const KEEP_EVERY: u32 = 5;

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
    looking: Task<()>,
    ticking: Task<()>,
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

fn setback(setback: &Setback) -> Toast {
    let title = match setback.kind {
        SetbackKind::Heartbeat => "没能打开心动模式",
        SetbackKind::Roam => "没能开始漫游",
        SetbackKind::Dislike => "没能告诉服务器你不喜欢这首歌",
    };
    Toast::new(title)
        .description(words::trouble(&setback.error))
        .tone(ToastTone::Error)
}

impl Playback {
    pub fn new(engine: &Engine) -> Self {
        Self {
            snapshot: engine.player().snapshot(),
            song: None,
            looking: Task::ready(()),
            ticking: Task::ready(()),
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
        if let PlayState::Failed(error) = &now.state
            && now.state != before.state
        {
            let failed = Toast::new("播放不下去了").description(words::trouble(error));
            toast(cx, failed.tone(ToastTone::Error));
        }
        if let Some(latest) = &now.setback
            && now.setback != before.setback
        {
            toast(cx, setback(latest));
        }
        let track = |snapshot: &Snapshot| snapshot.queue.current().map(|entry| entry.track);
        let is_other = track(now) != track(&before);
        let turned = is_other || is_moving(&now.state) != is_moving(&before.state);
        if (now.state == PlayState::Playing) != (before.state == PlayState::Playing) {
            self.tick(cx);
        }
        if is_other {
            self.look_up(cx);
        }
        if turned {
            cx.emit(Turned);
        }
        cx.notify();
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
                    let told = this.update(cx, |_, cx| {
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
    fn look_up(&mut self, cx: &mut Context<Self>) {
        self.looking = Task::ready(());
        let Some(track) = self.snapshot.queue.current().map(|entry| entry.track) else {
            self.song = None;
            return;
        };
        let everything = services(cx);
        let engine = &everything.engine;
        let Track::Song(id) = track else {
            self.song = None;
            return;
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
                return;
            };
            // It is taken over from there like all others.
            cx.update(|cx| {
                let profile = services(cx).engine.profile();
                drop(profile.cache_songs(vec![(*song).clone()]));
            });
        });
    }

    pub fn song(&self) -> Option<&Arc<Song>> {
        self.song.as_ref()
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
        let services = services(cx);
        let known = services.songs.read(cx);
        let list: Vec<Candidate> = songs.into_iter().map(|id| known.candidate(id)).collect();
        let origin = source.origin;
        if let Err(why) = services.engine.play(list, start, source) {
            return toast(cx, Toast::new(words::refused(why)));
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
