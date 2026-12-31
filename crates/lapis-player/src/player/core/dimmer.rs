//! Lowers the volume before the sleep timer expires and while another program
//! plays sound. Both share one factor, on top of the user's volume.

use super::*;

/// How long the volume decreases before the timer pauses playback.
const FADE_OUT: Duration = Duration::from_secs(30);
/// How often the volume changes meanwhile. The engine smooths the steps.
const STEP: Duration = Duration::from_millis(50);
/// The minimum time for a change between silence and full volume, for example
/// back to normal after the timer was canceled during the fade.
const FULL_CHANGE: Duration = Duration::from_secs(1);
/// The level while another program plays. The same as what Windows does during
/// calls by default.
const LOWERED: f32 = 0.2;

pub(super) struct Dimmer {
    /// The factor by which the volume is lowered at the moment.
    level: f32,
    /// The fade of the timer starts at full volume after this moment, even if
    /// less than [`FADE_OUT`] is left.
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

impl Core {
    /// Starts at the right level at once.
    pub(super) fn unpause(&mut self) {
        if self.paused {
            self.paused = false;
            self.dimmer.level = self.wanted_level();
            self.engine.set_dimming(self.dimmer.level);
        }
        self.cut_off = None;
    }

    /// Raises the volume for a preview while the queue is paused. The user has just
    /// started it, so nothing keeps it low.
    pub(super) fn undim(&mut self) {
        if self.paused {
            self.dimmer.level = 1.0;
            self.engine.set_dimming(1.0);
        }
    }

    /// If the timer is about to expire, its fade starts again at full volume.
    pub(super) fn restart_fade(&mut self) {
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

    /// The level without the timer.
    fn base_level(&self) -> f32 {
        match self.way {
            Some(Way::Lowered) => LOWERED,
            _ => 1.0,
        }
    }

    fn wanted_level(&self) -> f32 {
        let fade = self.fade_span().map_or(1.0, |(start, end)| {
            let left = end.saturating_duration_since(self.clock.now());
            let length = end.saturating_duration_since(start).max(STEP);
            // Squared, because loudness is not perceived linearly.
            left.div_duration_f32(length).min(1.0).powi(2)
        });
        self.base_level() * fade
    }

    /// Schedules the next change of the volume. Must be called after every change.
    /// While paused, the volume stays as it is: raising it could become audible
    /// before the pause takes effect.
    pub(super) fn fade(&mut self) {
        if self.paused {
            self.jobs.remove(&Errand::Dim);
            return;
        }
        if self.jobs.contains_key(&Errand::Dim) {
            return;
        }
        let now = self.clock.now();
        let is_at_base = self.dimmer.level == self.base_level();
        let wait = match self.fade_span() {
            Some((start, _)) if is_at_base && start > now => start - now,
            None if is_at_base => return,
            _ => STEP,
        };
        self.later(Errand::Dim, self.clock.sleep(wait), move |core, ()| {
            core.dim(now);
        });
    }

    /// `before` is the time of the last change.
    fn dim(&mut self, before: Instant) {
        let wanted = self.wanted_level();
        let since = self.clock.now().duration_since(before);
        let most = since.div_duration_f32(FULL_CHANGE);
        let level = &mut self.dimmer.level;
        *level = if (wanted - *level).abs() <= most {
            wanted
        } else {
            *level + most.copysign(wanted - *level)
        };
        self.engine.set_dimming(*level);
    }
}
