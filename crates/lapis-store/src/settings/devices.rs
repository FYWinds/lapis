//! The volume and equalizer of each output device.

use std::sync::Arc;

use super::{Gains, Settings, value::record};

/// Maximum number of devices to remember, not including the current one.
const MOST: usize = 20;

record! {
    DeviceSound {
        /// The system's identifier of the device.
        id: Arc<str>,
        /// In percent.
        volume: u8,
        /// Whether the equalizer is on.
        equalizer: bool,
        gains: Gains,
    }
}

impl Settings {
    /// Call this before playback moves to another output device. With
    /// `sound.per_device`, saves the volume and equalizer for the previous device
    /// and restores those of the new one. They stay unchanged if the new device
    /// was not used before.
    pub fn use_output(&mut self, id: &Arc<str>) {
        if self.remembered.output.as_ref() == Some(id) {
            return;
        }
        let per_device = self.sound.per_device;
        if per_device {
            self.save_sound();
        }
        self.remembered.output = Some(id.clone());
        if per_device {
            self.restore_sound();
        }
    }

    /// Changes `sound.per_device`. The values of all devices are kept while it is
    /// off, and those of the current device are restored when it is turned on.
    pub fn set_per_device(&mut self, on: bool) {
        if self.sound.per_device == on {
            return;
        }
        self.sound.per_device = on;
        if on {
            self.restore_sound();
        } else {
            self.save_sound();
        }
    }

    /// Undoes a reset of `sound.per_device`, which also changed the volume and
    /// equalizer in use. Call this before restoring `sound.volume_curve`, because
    /// the volume is converted to the current curve.
    pub fn undo_per_device(&mut self, before: &Self) {
        self.set_per_device(before.sound.per_device);
        if !before.sound.per_device {
            // Shared by all devices, so it does not matter which one is in use now.
            let gain = before.sound.volume_curve.gain(before.remembered.volume);
            self.remembered.volume = self.sound.volume_curve.percent(gain);
        }
        self.undo_equalizers(before);
    }

    /// Brings back the equalizer of every device that is known in `before`. By now
    /// another device may be in use than at that time.
    pub fn undo_equalizers(&mut self, before: &Self) {
        for device in &mut self.remembered.devices {
            if let Some((enabled, gains)) = before.equalizer_of(Some(&device.id)) {
                (device.equalizer, device.gains) = (enabled, gains);
            }
        }
        let current = if before.sound.per_device {
            before.equalizer_of(self.remembered.output.as_ref())
        } else {
            Some((before.equalizer.enabled, before.equalizer.gains))
        };
        if let Some((enabled, gains)) = current {
            (self.equalizer.enabled, self.equalizer.gains) = (enabled, gains);
        }
    }

    /// Returns whether the equalizer of a device is on, and its gains.
    fn equalizer_of(&self, id: Option<&Arc<str>>) -> Option<(bool, Gains)> {
        if self.sound.per_device && self.remembered.output.as_ref() == id {
            return Some((self.equalizer.enabled, self.equalizer.gains));
        }
        let mut devices = self.remembered.devices.iter();
        let found = devices.find(|device| Some(&device.id) == id)?;
        Some((found.equalizer, found.gains))
    }

    /// Whether the volume and equalizer in use still belong to the same device as
    /// in `before`.
    pub fn has_sound_of(&self, before: &Self) -> bool {
        !self.sound.per_device || self.remembered.output == before.remembered.output
    }

    fn save_sound(&mut self) {
        let Some(id) = self.remembered.output.clone() else {
            return;
        };
        let devices = &mut self.remembered.devices;
        devices.retain(|device| device.id != id);
        devices.truncate(MOST - 1);
        let sound = DeviceSound {
            id,
            volume: self.remembered.volume,
            equalizer: self.equalizer.enabled,
            gains: self.equalizer.gains,
        };
        devices.insert(0, sound);
    }

    fn restore_sound(&mut self) {
        let remembered = &mut self.remembered;
        let is_current = |device: &DeviceSound| Some(&device.id) == remembered.output.as_ref();
        let Some(at) = remembered.devices.iter().position(is_current) else {
            return;
        };
        let sound = remembered.devices.remove(at);
        // The file may have been edited by hand.
        remembered.volume = sound.volume.min(100);
        self.equalizer.enabled = sound.equalizer;
        self.equalizer.gains = sound.gains;
    }
}
