use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{Context, EventEmitter, Task};
use lapis_model::{
    Block, Error, ErrorKind, PlayMode, PlayState, Playability, PlaylistId, Quality, Song, SongId,
};
use lapis_ui::{Toast, ToastTone, toast};

use crate::services::services;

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
/// So many songs in a row that cannot be played end the search for one.
const PATIENCE: usize = 30;

/// Another song, or it plays instead of being paused. What rests on it need
/// not follow every second that passes.
pub struct Turned;

/// Stands in for the player until there is one. It keeps a queue and what the
/// interface shows, and counts seconds; it makes no sound.
pub struct Player {
    /// In the order it plays.
    queue: Vec<SongId>,
    at: usize,
    /// The queue before it was shuffled.
    ordered: Option<Vec<SongId>>,
    /// The playlist it was started from.
    source: Option<PlaylistId>,
    song: Option<Arc<Song>>,
    state: PlayState,
    mode: PlayMode,
    quality: Quality,
    position: Duration,
    loading: Task<()>,
    ticking: Task<()>,
}

impl EventEmitter<Turned> for Player {}

/// Why a song does not play, for the user.
pub fn blocked(why: Block) -> &'static str {
    match why {
        Block::NoCopyright => "没有版权，暂时不能播放",
        Block::Region => "所在的地区不能播放",
        Block::Payment => "要购买后才能播放",
        Block::DownloadOnly => "买了之后要下载才能播放",
        Block::Unsupported | Block::Unknown => "暂时不能播放",
    }
}

/// Some order, by the clock.
fn shuffle(songs: &mut [SongId]) {
    let mut seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(1, |since| since.as_nanos() as u64 | 1);
    for last in (1..songs.len()).rev() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        songs.swap(last, (seed % (last as u64 + 1)) as usize);
    }
}

impl Player {
    pub fn new() -> Self {
        Self {
            queue: Vec::new(),
            at: 0,
            ordered: None,
            source: None,
            song: None,
            state: PlayState::Empty,
            mode: PlayMode::default(),
            quality: Quality::Lossless,
            position: Duration::ZERO,
            loading: Task::ready(()),
            ticking: Task::ready(()),
        }
    }

    /// Stops and forgets the queue. How it plays stays as it was set.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.queue.clear();
        (self.at, self.position) = (0, Duration::ZERO);
        (self.ordered, self.source, self.song) = (None, None, None);
        self.loading = Task::ready(());
        self.set_state(PlayState::Empty, cx);
    }

    pub fn song(&self) -> Option<&Arc<Song>> {
        self.song.as_ref()
    }

    pub fn current(&self) -> Option<SongId> {
        self.queue.get(self.at).copied()
    }

    /// The playlist it was started from.
    pub fn source(&self) -> Option<PlaylistId> {
        self.source
    }

    /// Whether it is on its way through a song, or about to be.
    pub fn is_playing(&self) -> bool {
        matches!(self.state, PlayState::Playing | PlayState::Loading)
    }

    pub fn mode(&self) -> PlayMode {
        self.mode
    }

    pub fn quality(&self) -> Quality {
        self.quality
    }

    pub fn position(&self) -> Duration {
        self.position
    }

    /// What plays after the current song.
    pub fn upcoming(&self) -> &[SongId] {
        self.queue.get(self.at + 1..).unwrap_or_default()
    }

    /// Plays a list from one of its songs on.
    pub fn play(
        &mut self,
        songs: Vec<SongId>,
        at: usize,
        source: PlaylistId,
        cx: &mut Context<Self>,
    ) {
        if songs.is_empty() {
            return;
        }
        (self.queue, self.at) = (songs, at);
        (self.ordered, self.source) = (None, Some(source));
        if self.mode == PlayMode::Shuffle {
            self.shuffle();
        }
        self.begin(true, cx);
    }

    /// Plays a list in some order.
    pub fn play_shuffled(
        &mut self,
        mut songs: Vec<SongId>,
        source: PlaylistId,
        cx: &mut Context<Self>,
    ) {
        self.mode = PlayMode::Shuffle;
        let ordered = songs.clone();
        shuffle(&mut songs);
        self.play(songs, 0, source, cx);
        self.ordered = Some(ordered);
    }

    /// Goes on with one of the next songs, leaving out those before it.
    pub fn skip_to(&mut self, song: SongId, cx: &mut Context<Self>) {
        if let Some(ahead) = self.upcoming().iter().position(|&next| next == song) {
            self.at += 1 + ahead;
            self.begin(true, cx);
        }
    }

    pub fn play_next(&mut self, song: SongId, cx: &mut Context<Self>) {
        if self.current() == Some(song) {
            return;
        }
        if let Some(before) = self.queue.iter().position(|&queued| queued == song) {
            self.queue.remove(before);
            self.at -= usize::from(before < self.at);
        }
        let next = (self.at + 1).min(self.queue.len());
        self.queue.insert(next, song);
        if self.queue.len() == 1 {
            self.begin(true, cx);
        }
        cx.notify();
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        match self.state {
            PlayState::Playing | PlayState::Loading => self.set_state(PlayState::Paused, cx),
            PlayState::Paused if self.song.is_some() => self.set_state(PlayState::Playing, cx),
            PlayState::Paused | PlayState::Failed(_) => self.begin(true, cx),
            PlayState::Empty => {}
        }
    }

    /// To the next song (`1`) or the one before (`-1`).
    pub fn skip(&mut self, by: isize, cx: &mut Context<Self>) {
        if !self.queue.is_empty() {
            let count = self.queue.len() as isize;
            self.at = (self.at as isize + by).rem_euclid(count) as usize;
            self.begin(by > 0, cx);
        }
    }

    /// Jumps to a place in the song, from 0 to 1.
    pub fn seek(&mut self, to: f32, cx: &mut Context<Self>) {
        if let Some(song) = &self.song {
            self.position = song.duration.mul_f32(to.clamp(0., 1.));
            cx.notify();
        }
    }

    pub fn set_quality(&mut self, quality: Quality, cx: &mut Context<Self>) {
        self.quality = quality;
        cx.notify();
    }

    pub fn set_mode(&mut self, mode: PlayMode, cx: &mut Context<Self>) {
        self.mode = mode;
        if mode == PlayMode::Shuffle {
            if self.ordered.is_none() {
                self.shuffle();
            }
        } else if let Some(ordered) = self.ordered.take() {
            let current = self.current();
            // One played next meanwhile is in neither place: it stays here.
            let at = ordered.iter().position(|&song| Some(song) == current);
            if let Some(at) = at {
                (self.queue, self.at) = (ordered, at);
            }
        }
        cx.notify();
    }

    /// The current song first, then all others in some order.
    fn shuffle(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        self.ordered = Some(self.queue.clone());
        self.queue.swap(0, self.at);
        self.at = 0;
        shuffle(&mut self.queue[1..]);
    }

    fn set_state(&mut self, state: PlayState, cx: &mut Context<Self>) {
        self.state = state;
        self.ticking = if self.state == PlayState::Playing {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    if this.update(cx, |this, cx| this.tick(cx)).is_err() {
                        break;
                    }
                }
            })
        } else {
            Task::ready(())
        };
        cx.emit(Turned);
        cx.notify();
    }

    /// Starts the current song, or one beyond it that can be played.
    fn begin(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.position = Duration::ZERO;
        self.set_state(PlayState::Loading, cx);
        let songs = services(cx).songs.clone();
        self.loading = cx.spawn(async move |this, cx| {
            for _ in 0..PATIENCE {
                let Ok(Some(id)) = this.read_with(cx, |this, _| this.current()) else {
                    return;
                };
                let song = songs.update(cx, |songs, cx| songs.load(id, cx)).await;
                let playable = song
                    .as_ref()
                    .is_some_and(|song| song.access.play == Playability::Playable);
                let done = this.update(cx, |this, cx| {
                    if playable {
                        this.song = song;
                        this.set_state(PlayState::Playing, cx);
                    } else {
                        let count = this.queue.len();
                        let step = if forward { 1 } else { count - 1 };
                        this.at = (this.at + step) % count;
                    }
                    playable
                });
                if done.unwrap_or(true) {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                let error = Error::new(ErrorKind::NotFound, "no song of the queue plays");
                this.set_state(PlayState::Failed(error), cx);
                toast(cx, Toast::new("没有找到能播放的歌").tone(ToastTone::Error));
            });
        });
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        let Some(song) = &self.song else {
            return;
        };
        self.position += Duration::from_secs(1);
        if self.position >= song.duration {
            let last = self.at + 1 == self.queue.len();
            match self.mode {
                PlayMode::LoopOne => self.position = Duration::ZERO,
                PlayMode::Sequence if last => {
                    self.position = Duration::ZERO;
                    self.set_state(PlayState::Paused, cx);
                }
                _ => self.skip(1, cx),
            }
        }
        cx.notify();
    }
}
