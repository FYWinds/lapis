//! A track that is previewed while the others wait.

use super::{
    BLOCK, Lines, Notice, PreviewNotice,
    fade::{Curve, Fade, Ramp},
    is_zero, retire, scale, tell,
    voice::{Lengths, Voice},
};

/// Maximum number of tracks that fade out at once.
const FADING: usize = 2;

pub(super) struct Preview {
    current: Option<Voice>,
    /// Whether the engine was told that `current` is audible.
    is_flowing: bool,
    fading: [Option<Voice>; FADING],
    /// Zero when paused.
    level: Ramp,
}

/// What a call of [`Preview::mix`] means for the other tracks.
pub(super) enum Mixed {
    Nothing,
    /// The track is audible.
    Sound,
    /// The track has just ended.
    End,
}

impl Preview {
    pub fn new() -> Self {
        Self {
            current: None,
            is_flowing: false,
            fading: Default::default(),
            level: Ramp::at(1.0),
        }
    }

    pub fn voice(&self) -> Option<&Voice> {
        self.current.as_ref()
    }

    pub fn voice_mut(&mut self) -> Option<&mut Voice> {
        self.current.as_mut()
    }

    pub fn level(&self) -> &Ramp {
        &self.level
    }

    /// The voice and how much of it was played.
    pub fn played(&self) -> Option<(u64, u64)> {
        let voice = self.current.as_ref()?;
        Some((voice.serial, voice.played()))
    }

    pub fn start(&mut self, mut voice: Voice, lengths: Lengths, lines: &mut Lines) {
        self.end(lengths, lines);
        voice.fade = Fade::rising(Curve::EqualPower, lengths.hold);
        self.current = Some(voice);
        self.level = Ramp::at(1.0);
    }

    pub fn pause(&mut self, is_paused: bool, lengths: Lengths) {
        self.level
            .go(if is_paused { 0.0 } else { 1.0 }, lengths.edge);
    }

    pub fn end(&mut self, lengths: Lengths, lines: &mut Lines) {
        self.is_flowing = false;
        let Some(mut voice) = self.current.take() else {
            return;
        };
        let slot = self.fading.iter_mut().find(|slot| slot.is_none());
        match slot.filter(|_| !is_zero(&self.level) && voice.is_flowing()) {
            Some(slot) => {
                voice.fade = voice.fade.falling(Curve::EqualPower, lengths.hold);
                *slot = Some(voice);
            }
            None => retire(&mut lines.retired, Some(voice)),
        }
    }

    /// Whether the next `frames` can be rendered without waiting for data. The
    /// others do not wait for a track that is not audible yet.
    pub fn is_ready(&self, frames: usize, lengths: Lengths) -> bool {
        is_zero(&self.level)
            || self.current.as_ref().is_none_or(|voice| {
                !voice.is_flowing() && voice.played() == 0 || voice.can_play(frames, lengths)
            })
    }

    /// Adds the next frames to `out`, which is not longer than a block.
    pub fn mix(&mut self, out: &mut [f32], lengths: Lengths, lines: &mut Lines) -> Mixed {
        for slot in &mut self.fading {
            if let Some(voice) = slot {
                voice.mix(out, false, lengths);
                if voice.fade.is_silent() || voice.is_over() || !voice.is_flowing() {
                    retire(&mut lines.retired, slot.take());
                }
            }
        }
        if is_zero(&self.level) {
            return Mixed::Nothing;
        }
        let Some(voice) = &mut self.current else {
            return Mixed::Nothing;
        };
        if self.level.left() > 0 {
            let mut own = [0.0; 2 * BLOCK];
            let own = &mut own[..out.len()];
            voice.mix(own, false, lengths);
            scale(own, &mut self.level);
            for (out, own) in out.iter_mut().zip(own) {
                *out += *own;
            }
        } else {
            voice.mix(out, false, lengths);
        }

        let serial = voice.serial;
        if voice.is_over() {
            let notice = if voice.is_broken() {
                PreviewNotice::Broken
            } else {
                PreviewNotice::Ended
            };
            tell(&mut lines.notices, Notice::Preview(serial, notice));
            retire(&mut lines.retired, self.current.take());
            self.is_flowing = false;
            return Mixed::End;
        }
        let is_flowing = voice.is_flowing() && voice.played() > 0;
        if is_flowing != self.is_flowing {
            self.is_flowing = is_flowing;
            let notice = if is_flowing {
                PreviewNotice::Flowing
            } else {
                PreviewNotice::Starved
            };
            tell(&mut lines.notices, Notice::Preview(serial, notice));
        }
        if is_flowing {
            Mixed::Sound
        } else {
            Mixed::Nothing
        }
    }
}
