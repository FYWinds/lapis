//! The sleep timer.

use super::*;

/// How long the volume decreases before the timer pauses playback.
const FADE_OUT: Duration = Duration::from_secs(30);
/// How often the volume changes meanwhile. The engine smooths the steps.
const STEP: Duration = Duration::from_millis(50);
/// The minimum time for a change between silence and full volume, for example
/// back to normal after the timer was canceled during the fade.
const FADE_BACK: Duration = Duration::from_secs(1);
/// The end of a chapter counts as reached this much earlier.
const SLACK: Duration = Duration::from_millis(20);

/// The fade at the end of the timer.
pub(super) struct Dimmer {
    /// The factor by which the volume is lowered at the moment.
    level: f32,
    /// The fade starts at full volume after this moment, even if less than
    /// [`FADE_OUT`] is left.
    after: Instant,
}

impl Dimmer {
    pub fn new(now: Instant) -> Self {
        Self {
            level: 1.0,
            after: now,
        }
    }
}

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
            return self.set_timer(if has_chapters {
                Timer::ChapterEnd
            } else {
                Timer::TrackEnd
            });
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

    /// Must be called after every change. `plays` is whether audio is playing.
    pub(super) fn follow_timer(&mut self, plays: bool) {
        self.await_chapter_end(plays);
        self.fade();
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

    fn await_chapter_end(&mut self, plays: bool) {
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

    // The fade.

    /// Resumes at full volume. If the timer is about to expire, the fade starts
    /// again.
    pub(super) fn unpause(&mut self) {
        if self.paused {
            self.paused = false;
            self.dimmer.level = 1.0;
            self.restart_fade();
            self.apply_volume();
        }
        self.cut_off = None;
    }

    pub(super) fn apply_volume(&self) {
        let volume = self.settings.volume * self.dimmer.level;
        self.engine.set_volume(volume);
    }

    fn restart_fade(&mut self) {
        self.dimmer.after = self.clock.now();
        self.jobs.remove(&Errand::Dim);
    }

    /// When the volume starts to decrease and when the timer expires.
    fn fade_span(&self) -> Option<(Instant, Instant)> {
        let Some(Timer::At(end)) = self.timer else {
            return None;
        };
        let fades = self.settings.timer_fades && !self.settings.timer_finishes;
        let start = end.checked_sub(FADE_OUT)?.max(self.dimmer.after);
        fades.then_some((start, end))
    }

    /// Schedules the next change of the volume. While paused, the volume stays as
    /// it is: raising it could become audible before the pause takes effect.
    fn fade(&mut self) {
        if self.paused {
            self.jobs.remove(&Errand::Dim);
            return;
        }
        if self.jobs.contains_key(&Errand::Dim) {
            return;
        }
        let now = self.clock.now();
        let is_full = self.dimmer.level == 1.0;
        let wait = match self.fade_span() {
            Some((start, _)) if is_full && start > now => start - now,
            None if is_full => return,
            _ => STEP,
        };
        self.later(Errand::Dim, self.clock.sleep(wait), move |core, ()| {
            core.dim(now);
        });
    }

    /// `before` is the time of the last change.
    fn dim(&mut self, before: Instant) {
        let now = self.clock.now();
        let wanted = self.fade_span().map_or(1.0, |(start, end)| {
            let left = end.saturating_duration_since(now);
            let length = end.saturating_duration_since(start).max(STEP);
            // Squared, because loudness is not perceived linearly.
            left.div_duration_f32(length).min(1.0).powi(2)
        });
        let most = now.duration_since(before).div_duration_f32(FADE_BACK);
        let level = &mut self.dimmer.level;
        *level = if (wanted - *level).abs() <= most {
            wanted
        } else {
            *level + most.copysign(wanted - *level)
        };
        self.apply_volume();
    }
}
