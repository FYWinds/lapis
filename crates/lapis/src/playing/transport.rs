//! What the player buttons and shortcuts do. Shared by all windows and by the
//! controls the system provides.

use std::time::Duration;

use gpui::{App, InteractiveElement};
use lapis_model::PlayState;
use lapis_player::{Player, queue::Queue};
use lapis_ui::IconName;

use crate::app::keys::{
    DesktopLyrics, LeapBack, LeapOn, Next, PlayPause, Previous, VolumeDown, VolumeUp,
};
use crate::playing::roaming;
use crate::services::services;
use crate::text::{common, playing_controls as text};

/// The podcast speeds offered as presets.
pub const SPEEDS: [f32; 5] = [0.75, 1., 1.25, 1.5, 2.];
/// The volume change per key press or scroll step, in percent.
pub const VOLUME_STEP: i16 = 5;
/// How far the buttons next to the play button jump in a podcast.
const LEAP: Duration = Duration::from_secs(15);
/// How far the arrow keys jump in a song.
const STEP: Duration = Duration::from_secs(5);

/// The current state of the player buttons.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Buttons {
    pub back: Back,
    pub play: Play,
    /// Whether there is a current track.
    pub is_there: bool,
    /// Whether roaming is still waiting for its next song.
    pub is_waiting: bool,
}

/// The button before the play button.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Back {
    #[default]
    Previous,
    /// Roaming cannot go back, so the user can only dislike the song.
    Dislike,
    /// Jumps back a few seconds in a podcast.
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
            Back::Previous => (IconName::SkipBackFilled, common::previous()),
            Back::Dislike => (IconName::ThumbsDown, common::dislike()),
            Back::Leap => (IconName::Rewind, common::leap_back()),
        }
    }

    pub fn play_face(self) -> (IconName, &'static str) {
        match self.play {
            Play::Start => (IconName::PlayFilled, common::play()),
            Play::Pause => (IconName::PauseFilled, common::pause()),
            Play::Retry => (IconName::PlayFilled, common::retry()),
        }
    }

    pub fn on_face(self) -> (IconName, &'static str) {
        if self.is_episode() {
            (IconName::FastForward, common::leap_on())
        } else {
            (IconName::SkipForwardFilled, common::next())
        }
    }
}

pub fn player(cx: &App) -> &Player {
    services(cx).engine.player()
}

pub fn queue(cx: &App) -> &Queue {
    &services(cx).playback.read(cx).snapshot().queue
}

/// Runs the action of the button before the play button.
pub fn back(cx: &mut App) {
    match Buttons::get(cx).back {
        Back::Previous => player(cx).previous(),
        Back::Dislike => roaming::dislike_song(cx),
        Back::Leap => leap(true, cx),
    }
}

/// Runs the action of the button after the play button.
pub fn on(cx: &App) {
    if Buttons::get(cx).is_episode() {
        leap(false, cx);
    } else {
        player(cx).next();
    }
}

/// Seeks to a position in the track, from 0 to 1.
pub fn seek(to: f32, cx: &App) {
    let player = player(cx);
    if let Some(length) = player.position().length {
        player.seek(length.mul_f32(to.clamp(0., 1.)));
    }
}

/// Jumps forward or back in a podcast.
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

/// Sets the playback speed of podcasts.
pub fn set_speed(speed: f32, cx: &mut App) {
    let now = services(cx).settings.read(cx).remembered.podcast_speed;
    if (now - speed).abs() > 0.001 {
        crate::settings::change(cx, |settings| settings.remembered.podcast_speed = speed);
    }
}

/// Switches to the next faster preset speed for podcasts, or back to the
/// slowest one after the fastest.
pub fn next_speed(cx: &mut App) {
    let speed = services(cx).settings.read(cx).remembered.podcast_speed;
    let faster = SPEEDS.iter().find(|it| **it > speed + 0.001);
    set_speed(*faster.unwrap_or(&SPEEDS[0]), cx);
}

/// Changes the volume by some percent and unmutes.
pub fn turn_volume(by: i16, cx: &mut App) {
    crate::settings::change(cx, |settings| {
        let volume = i16::from(settings.remembered.volume) + by;
        settings.remembered.volume = volume.clamp(0, 100) as u8;
        settings.remembered.muted = false;
    });
}

/// Toggles the desktop lyrics and returns the message to show.
pub fn toggle_desktop_lyrics(cx: &mut App) -> &'static str {
    let shown = !services(cx).settings.read(cx).desktop_lyrics.shown;
    crate::settings::change(cx, |settings| settings.desktop_lyrics.shown = shown);
    if shown {
        text::show_lyrics_said()
    } else {
        text::hide_lyrics_said()
    }
}

/// Handles the player shortcuts that are the same in every window. The previous
/// and next track keys always change the track, even during a podcast, because
/// that is how they are labeled.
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
