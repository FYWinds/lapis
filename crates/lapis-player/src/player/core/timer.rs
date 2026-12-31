//! The sleep timer.

use super::*;

/// The end of a chapter counts as reached this much earlier.
const SLACK: Duration = Duration::from_millis(20);

/// The chapters of an episode.
pub(super) struct Chapters {
    track: Track,
    /// Sorted.
    starts: Vec<Duration>,
}

impl Core {
    pub fn set_timer(&mut self, timer: Timer) {
        self.timer = Some(timer);
        self.timer_changed();
    }

    pub fn stop_in(&mut self, time: Duration) {
        let Some(at) = self.clock.now().checked_add(time) else {
            // Too far in the future to ever expire.
            return self.cancel_timer();
        };
        self.set_timer(Timer::At(at));
        self.later(Errand::Alarm, self.clock.sleep(time), |core, ()| {
            core.time_up();
        });
    }

    pub fn cancel_timer(&mut self) {
        self.timer = None;
        self.timer_changed();
    }

    fn timer_changed(&mut self) {
        self.is_time_up = false;
        self.jobs.remove(&Errand::Alarm);
        self.restart_fade();
        self.plan();
    }

    fn time_up(&mut self) {
        // After a failure, playback could continue at any time without the user.
        let has_sound = matches!(self.now, Now::Track { .. })
            && matches!(
                self.snapshot().state,
                PlayState::Playing | PlayState::Loading
            );
        if self.settings.timer_finishes && has_sound {
            let has_chapters = self.chapters().is_some();
            self.set_timer(if has_chapters {
                Timer::ChapterEnd
            } else {
                Timer::TrackEnd
            });
            self.is_time_up = true;
            return;
        }
        self.pause();
        self.cancel_timer();
    }

    pub fn set_timer_fades(&mut self, fades: bool) {
        self.settings.timer_fades = fades;
        self.jobs.remove(&Errand::Dim);
    }

    pub fn set_timer_finishes(&mut self, finishes: bool) {
        self.settings.timer_finishes = finishes;
        self.jobs.remove(&Errand::Dim);
    }

    /// Whether the timer pauses playback when the current track ends.
    pub(super) fn stops_at_end(&self) -> bool {
        matches!(self.timer, Some(Timer::TrackEnd | Timer::ChapterEnd))
    }

    /// Called when the current track ends. Returns whether the timer pauses
    /// playback now, and clears it.
    pub(super) fn take_track_end(&mut self) -> bool {
        let stops = self.stops_at_end();
        if stops {
            self.timer = None;
        }
        stops
    }

    // Chapters.

    pub fn set_chapters(&mut self, track: Track, starts: Vec<Duration>) {
        self.chapters = Some(Chapters { track, starts });
        self.recheck_chapter();
    }

    /// Whether the current track may have chapters. Those of an episode become
    /// known only after it has started.
    fn may_have_chapters(&self) -> bool {
        match self.track() {
            Some(track @ Track::Episode(_)) => {
                let known = self.chapters.as_ref();
                known.is_none_or(|known| known.track != track) || self.chapters().is_some()
            }
            _ => false,
        }
    }

    /// The start positions of the chapters of the current track.
    fn chapters(&self) -> Option<&[Duration]> {
        let chapters = self.chapters.as_ref()?;
        let is_cut = chapters.starts.iter().any(|start| !start.is_zero());
        (is_cut && self.track() == Some(chapters.track)).then_some(&chapters.starts)
    }

    /// Must be called when the end of the chapter may come sooner than expected,
    /// and when the track or its chapters change.
    pub(super) fn recheck_chapter(&mut self) {
        if self.timer == Some(Timer::ChapterEnd) {
            self.jobs.remove(&Errand::Alarm);
            if !self.may_have_chapters() {
                self.timer = Some(Timer::TrackEnd);
            }
        }
    }

    /// Must be called after every change. `plays` is whether audio is playing.
    pub(super) fn await_chapter_end(&mut self, plays: bool) {
        if self.timer != Some(Timer::ChapterEnd) {
            return;
        }
        if !plays {
            self.jobs.remove(&Errand::Alarm);
            return;
        }
        if self.jobs.contains_key(&Errand::Alarm) {
            return;
        }
        let at = self.at();
        let mut starts = self.chapters().into_iter().flatten();
        // The last chapter ends with the track.
        let Some(end) = starts.find(|start| **start > at + SLACK).copied() else {
            return;
        };
        let rest = (end - at).div_f32(self.speed());
        self.later(Errand::Alarm, self.clock.sleep(rest), move |core, ()| {
            // The audio may be late. In that case, this is called again.
            if core.at() + SLACK >= end {
                core.pause();
                core.cancel_timer();
            }
        });
    }
}
