use std::time::Duration;

use gpui::{Context, Task};
use lapis_ui::Repeat;

use crate::fixtures::{self, Track};

/// Stands in for the player until there is one. It keeps what the player bar
/// shows and counts seconds; it makes no sound.
pub struct FakePlayer {
    pub playlist: usize,
    pub track: usize,
    pub playing: bool,
    pub liked: bool,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub elapsed: u32,
    /// A track asked to play next, ahead of the playlist's order.
    next: Option<(usize, usize)>,
    ticker: Option<Task<()>>,
}

impl FakePlayer {
    pub fn new() -> Self {
        Self {
            playlist: 0,
            track: 3,
            playing: false,
            liked: true,
            shuffle: false,
            repeat: Repeat::Off,
            elapsed: 47,
            next: None,
            ticker: None,
        }
    }

    pub fn current(&self) -> &'static Track {
        &fixtures::playlists()[self.playlist].tracks[self.track]
    }

    /// Position in the current track, from 0 to 1.
    pub fn progress(&self) -> f32 {
        self.elapsed as f32 / self.current().seconds as f32
    }

    pub fn play(&mut self, playlist: usize, track: usize, cx: &mut Context<Self>) {
        (self.playlist, self.track, self.elapsed) = (playlist, track, 0);
        self.set_playing(true, cx);
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        self.set_playing(!self.playing, cx);
    }

    pub fn toggle_like(&mut self, cx: &mut Context<Self>) {
        self.liked = !self.liked;
        cx.notify();
    }

    pub fn toggle_shuffle(&mut self, cx: &mut Context<Self>) {
        self.shuffle = !self.shuffle;
        cx.notify();
    }

    pub fn cycle_repeat(&mut self, cx: &mut Context<Self>) {
        self.repeat = self.repeat.next();
        cx.notify();
    }

    /// Jumps to a position in the current track, from 0 to 1.
    pub fn seek(&mut self, position: f32, cx: &mut Context<Self>) {
        let seconds = self.current().seconds;
        self.elapsed = ((position.clamp(0., 1.) * seconds as f32) as u32).min(seconds - 1);
        cx.notify();
    }

    /// Makes a track the one that plays after the current one.
    pub fn queue_next(&mut self, playlist: usize, track: usize, cx: &mut Context<Self>) {
        self.next = Some((playlist, track));
        cx.notify();
    }

    /// The tracks that play after the current one, as `(playlist, track)`.
    pub fn upcoming(&self, count: usize) -> Vec<(usize, usize)> {
        let (mut playlist, mut track) = (self.playlist, self.track);
        let mut upcoming = Vec::with_capacity(count);
        if let Some(next) = self.next {
            upcoming.push(next);
            (playlist, track) = next;
        }
        while upcoming.len() < count {
            track = (track + 1) % fixtures::playlists()[playlist].tracks.len();
            upcoming.push((playlist, track));
        }
        upcoming
    }

    /// Turns shuffle on and starts the playlist at a track picked by the clock.
    pub fn play_shuffled(&mut self, playlist: usize, cx: &mut Context<Self>) {
        let count = fixtures::playlists()[playlist].tracks.len();
        let pick = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.subsec_nanos() as usize);
        self.shuffle = true;
        self.play(playlist, pick % count, cx);
    }

    /// Moves to the next (`1`) or previous (`-1`) track, wrapping around. A
    /// track queued to play next comes first.
    pub fn skip(&mut self, by: isize, cx: &mut Context<Self>) {
        match self.next.take().filter(|_| by > 0) {
            Some((playlist, track)) => (self.playlist, self.track) = (playlist, track),
            None => {
                let count = fixtures::playlists()[self.playlist].tracks.len() as isize;
                self.track = (self.track as isize + by).rem_euclid(count) as usize;
            }
        }
        self.elapsed = 0;
        cx.notify();
    }

    fn set_playing(&mut self, playing: bool, cx: &mut Context<Self>) {
        self.playing = playing;
        // Dropping the task stops the clock.
        self.ticker = playing.then(|| {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    if this.update(cx, |this, cx| this.tick(cx)).is_err() {
                        break;
                    }
                }
            })
        });
        cx.notify();
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        self.elapsed += 1;
        if self.elapsed >= self.current().seconds {
            match self.repeat {
                Repeat::One => self.elapsed = 0,
                Repeat::Off | Repeat::All => self.skip(1, cx),
            }
        }
        cx.notify();
    }
}
