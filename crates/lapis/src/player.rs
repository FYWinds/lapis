use std::time::Duration;

use gpui::{Context, Task};

use crate::fixtures::{self, Track};

/// Stands in for the player until there is one. It keeps what the player bar
/// shows and counts seconds; it makes no sound.
pub struct FakePlayer {
    pub playlist: usize,
    pub track: usize,
    pub playing: bool,
    pub liked: bool,
    pub elapsed: u32,
    ticker: Option<Task<()>>,
}

impl FakePlayer {
    pub fn new() -> Self {
        Self {
            playlist: 0,
            track: 3,
            playing: false,
            liked: true,
            elapsed: 47,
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

    /// Moves to the next (`1`) or previous (`-1`) track, wrapping around.
    pub fn skip(&mut self, by: isize, cx: &mut Context<Self>) {
        let count = fixtures::playlists()[self.playlist].tracks.len() as isize;
        self.track = (self.track as isize + by).rem_euclid(count) as usize;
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
            self.skip(1, cx);
        }
        cx.notify();
    }
}
