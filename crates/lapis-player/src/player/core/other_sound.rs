//! Lowers or pauses the music while another program plays sound. The engine
//! decides what counts as such; see [`Engine::listen`].
//!
//! What the user does always takes precedence: after a manual pause nothing
//! resumes, and after a manual start the current sound is accepted.

use super::*;

/// What is done to the music.
pub(super) enum Way {
    Lowered,
    Paused {
        /// The device that was playing.
        device: Option<DeviceId>,
        since: Instant,
    },
}

impl Core {
    /// Adapts to the other programs and to every change of `paused`. Must be
    /// called after every change.
    pub(super) fn mind_other_sound(&mut self) {
        if self.paused && matches!(self.way, Some(Way::Lowered)) {
            self.set_lowered(false);
        }
        let is_waiting = matches!(self.way, Some(Way::Paused { .. }));
        let listens = self.settings.other_sound != OtherSound::Ignore
            && (!self.paused || is_waiting && self.track().is_some());
        if listens != self.listens {
            self.listens = listens;
            self.engine.listen(listens);
            self.other = None;
        }
        match (&self.other, &self.way) {
            (Some(_), None) if self.is_audible() => self.make_way(),
            (None, Some(_)) => self.come_back(),
            _ => {}
        }
    }

    fn make_way(&mut self) {
        if self.settings.other_sound == OtherSound::Lower {
            return self.set_lowered(true);
        }
        self.from = self.at();
        self.paused = true;
        self.engine.fade_out();
        if self.is_time_up && self.stops_at_end() {
            // Only the rest of the track was left, which nobody waits for.
            return self.cancel_timer();
        }
        self.way = Some(Way::Paused {
            device: self.output.as_ref().map(|device| device.id.clone()),
            since: self.clock.now(),
        });
        self.later(
            Errand::GiveUp,
            self.clock.sleep(MAKE_WAY_FOR),
            |core, ()| core.give_up(),
        );
    }

    fn come_back(&mut self) {
        match self.way {
            Some(Way::Lowered) => self.set_lowered(false),
            // `GiveUp` can be late: its time may not pass while the computer is
            // asleep.
            Some(Way::Paused { since, .. })
                if self.clock.now().duration_since(since) >= MAKE_WAY_FOR =>
            {
                self.give_up();
            }
            Some(Way::Paused { .. }) => {
                self.stay_paused();
                self.play_on(Engine::fade_in);
            }
            None => {}
        }
    }

    /// The user may no longer expect any sound.
    fn give_up(&mut self) {
        self.stay_paused();
        if self.stops_at_end() {
            self.cancel_timer();
        }
    }

    fn set_lowered(&mut self, is_lowered: bool) {
        self.way = is_lowered.then_some(Way::Lowered);
        // It may be waiting for the fade of the timer.
        self.jobs.remove(&Errand::Dim);
    }

    /// Prevents the music from resuming by itself.
    pub(super) fn stay_paused(&mut self) {
        self.jobs.remove(&Errand::GiveUp);
        self.way.take_if(|way| matches!(way, Way::Paused { .. }));
    }

    /// Must be called when the user starts the music.
    pub(super) fn accept_other_sound(&mut self) {
        self.stay_paused();
        self.other = None;
        self.engine.accept_programs();
    }

    /// The engine pauses if the device chosen by the user is removed, but not
    /// while it has no output open.
    pub(super) fn check_paused_device(&mut self) {
        if let Some(Way::Paused {
            device: Some(device),
            ..
        }) = &self.way
            && self.settings.device.as_ref() == Some(device)
            && !self.devices.iter().any(|there| there.id == *device)
        {
            self.stay_paused();
        }
    }

    pub fn set_other_sound(&mut self, other_sound: OtherSound) {
        let is_on = other_sound != OtherSound::Ignore;
        if is_on != (self.settings.other_sound != OtherSound::Ignore) {
            self.engine.set_own_ducking(is_on);
        }
        // The music is then lowered or paused again, depending on the setting.
        self.come_back();
        self.settings.other_sound = other_sound;
    }

    pub fn set_ignored_programs(&mut self, files: Arc<[Arc<str>]>) {
        self.engine.ignore_programs(files.clone());
        self.settings.ignored_programs = files;
    }
}
