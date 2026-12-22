//! What the buttons and the keys for the player do, the same in every window
//! and wherever the system has some of its own.

use std::time::Duration;

use gpui::{App, InteractiveElement};
use lapis_model::PlayState;
use lapis_player::{Player, queue::Queue};
use lapis_ui::IconName;

use crate::{
    keys::{DesktopLyrics, LeapBack, LeapOn, Next, PlayPause, Previous, VolumeDown, VolumeUp},
    roaming,
    services::services,
};

/// How fast a podcast can play by one press.
pub const SPEEDS: [f32; 5] = [0.75, 1., 1.25, 1.5, 2.];
/// How much louder or quieter one press makes it, in percent.
pub const VOLUME_STEP: i16 = 5;
/// How far the buttons beside the large one jump in a podcast.
const LEAP: Duration = Duration::from_secs(15);
/// How far an arrow jumps in a song.
const STEP: Duration = Duration::from_secs(5);

/// The buttons that work the player, as they are now.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Buttons {
    pub back: Back,
    pub play: Play,
    /// There is something to work them for.
    pub is_there: bool,
    /// The next song of the radio is not there yet.
    pub is_waiting: bool,
}

/// What stands before the large button.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Back {
    #[default]
    Previous,
    /// Roaming has no way back. One can only say that the song is not wanted.
    Dislike,
    /// Some seconds in a podcast.
    Leap,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Play {
    #[default]
    Start,
    Pause,
    Retry,
}

impl Buttons {
    pub fn get(cx: &App) -> Self {
        let playback = services(cx).playback.read(cx);
        let snapshot = playback.snapshot();
        let queue = &snapshot.queue;
        Self {
            back: if playback.is_episode() {
                Back::Leap
            } else if queue.is_roaming() {
                Back::Dislike
            } else {
                Back::Previous
            },
            play: match snapshot.state {
                PlayState::Failed(_) => Play::Retry,
                _ if playback.is_playing() => Play::Pause,
                _ => Play::Start,
            },
            is_there: playback.track().is_some(),
            is_waiting: queue.is_roaming() && queue.roam().is_waiting(),
        }
    }

    pub fn is_episode(self) -> bool {
        self.back == Back::Leap
    }

    pub fn is_playing(self) -> bool {
        self.play == Play::Pause
    }

    pub fn can_go_on(self) -> bool {
        self.is_there && !self.is_waiting
    }

    pub fn back_face(self) -> (IconName, &'static str) {
        match self.back {
            Back::Previous => (IconName::SkipBackFilled, "上一首"),
            Back::Dislike => (IconName::ThumbsDown, "不喜欢"),
            Back::Leap => (IconName::Rewind, "退 15 秒"),
        }
    }

    pub fn play_face(self) -> (IconName, &'static str) {
        match self.play {
            Play::Start => (IconName::PlayFilled, "播放"),
            Play::Pause => (IconName::PauseFilled, "暂停"),
            Play::Retry => (IconName::PlayFilled, "再试一次"),
        }
    }

    pub fn on_face(self) -> (IconName, &'static str) {
        if self.is_episode() {
            (IconName::FastForward, "进 15 秒")
        } else {
            (IconName::SkipForwardFilled, "下一首")
        }
    }
}

pub fn player(cx: &App) -> &Player {
    services(cx).engine.player()
}

pub fn queue(cx: &App) -> &Queue {
    &services(cx).playback.read(cx).snapshot().queue
}

/// Does what the button before the large one stands for.
pub fn back(cx: &mut App) {
    match Buttons::get(cx).back {
        Back::Previous => player(cx).previous(),
        Back::Dislike => roaming::dislike_song(cx),
        Back::Leap => leap(true, cx),
    }
}

/// The same for the one after it.
pub fn on(cx: &App) {
    if Buttons::get(cx).is_episode() {
        leap(false, cx);
    } else {
        player(cx).next();
    }
}

/// Jumps to a place in the track, from 0 to 1.
pub fn seek(to: f32, cx: &App) {
    let player = player(cx);
    if let Some(length) = player.position().length {
        player.seek(length.mul_f32(to.clamp(0., 1.)));
    }
}

/// Jumps on in a podcast, or back.
pub fn leap(back: bool, cx: &App) {
    jump(LEAP, back, cx);
}

fn jump(by: Duration, back: bool, cx: &App) {
    let player = player(cx);
    let at = player.position();
    let to = if back {
        at.at.saturating_sub(by)
    } else {
        at.length
            .map_or(at.at + by, |length| (at.at + by).min(length))
    };
    player.seek(to);
}

/// Sets how fast podcasts play.
pub fn set_speed(speed: f32, cx: &App) {
    let preferences = services(cx).engine.preferences();
    if (preferences.get().remembered.podcast_speed - speed).abs() > 0.001 {
        preferences.update(|settings| settings.remembered.podcast_speed = speed);
    }
}

/// Podcasts go on at the next speed there is.
pub fn next_speed(cx: &App) {
    let speed = services(cx).settings.read(cx).remembered.podcast_speed;
    let faster = SPEEDS.iter().find(|it| **it > speed + 0.001);
    set_speed(*faster.unwrap_or(&SPEEDS[0]), cx);
}

/// Makes it louder or quieter by some percent.
pub fn turn_volume(by: i16, cx: &App) {
    let preferences = services(cx).engine.preferences();
    preferences.update(|settings| {
        let volume = i16::from(settings.remembered.volume) + by;
        settings.remembered.volume = volume.clamp(0, 100) as u8;
        settings.remembered.muted = false;
    });
}

/// Shows the lyrics on the desktop or hides them, and says which.
pub fn toggle_desktop_lyrics(cx: &App) -> &'static str {
    let preferences = services(cx).engine.preferences();
    let shown = !preferences.get().desktop_lyrics.shown;
    preferences.update(|settings| settings.desktop_lyrics.shown = shown);
    if shown {
        "桌面歌词已打开"
    } else {
        "桌面歌词已关闭"
    }
}

/// Has the keys work the player that mean the same in every window. Those for
/// songs go to other songs whatever plays: that is what is written on them.
pub fn on_keys<E: InteractiveElement>(element: E) -> E {
    let jump = |back: bool, cx: &App| {
        let is_episode = Buttons::get(cx).is_episode();
        jump(if is_episode { LEAP } else { STEP }, back, cx);
    };
    element
        .on_action(|_: &PlayPause, _, cx| services(cx).playback.read(cx).toggle(cx))
        .on_action(|_: &Previous, _, cx| player(cx).previous())
        .on_action(|_: &Next, _, cx| player(cx).next())
        .on_action(move |_: &LeapBack, _, cx| jump(true, cx))
        .on_action(move |_: &LeapOn, _, cx| jump(false, cx))
        .on_action(|_: &VolumeUp, _, cx| turn_volume(VOLUME_STEP, cx))
        .on_action(|_: &VolumeDown, _, cx| turn_volume(-VOLUME_STEP, cx))
        .on_action(|_: &DesktopLyrics, _, cx| {
            toggle_desktop_lyrics(cx);
        })
}
