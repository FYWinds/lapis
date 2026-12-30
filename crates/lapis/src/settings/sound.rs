//! The output device and the volume.

use std::sync::Arc;

use gpui::{App, Context, Window};
use lapis_model::PlayState;
use lapis_player::Device;
use lapis_store::{
    Settings,
    settings::{Output, VolumeCurve},
};
use lapis_ui::SelectOption;

use super::Shows;
use super::item::{Field, Group, Item, Setting, setting};
use super::parts::{self, value};
use crate::services::services;
use crate::text::{common, settings_sound as text};

/// The output devices, as reported by the player.
#[derive(PartialEq)]
struct Outputs {
    devices: Arc<[Device]>,
    /// The device in use, while something is playing.
    heard: Option<Arc<str>>,
    is_paused: bool,
}

impl Outputs {
    fn now(cx: &App) -> Self {
        let snapshot = services(cx).playback.read(cx).snapshot();
        let output = snapshot.output.as_ref();
        let sounds = matches!(snapshot.state, PlayState::Playing | PlayState::Loading);
        Self {
            devices: snapshot.devices.clone(),
            heard: output.filter(|_| sounds).map(|output| output.name.clone()),
            is_paused: snapshot.state == PlayState::Paused,
        }
    }

    /// The error message if the chosen device is not available.
    fn missing(&self, chosen: &Output) -> Option<String> {
        if self.devices.iter().any(|device| device.id.0 == chosen.id) {
            return None;
        }
        let name = &chosen.name;
        Some(match &self.heard {
            _ if self.is_paused => text::output_lost_paused(name),
            Some(other) => text::output_lost_replaced(name, other),
            None => text::output_lost(name),
        })
    }
}

/// The switch for one sound per device. It also changes the current sound.
struct PerDevice;

impl Setting for PerDevice {
    fn differs(&self, one: &Settings, other: &Settings) -> bool {
        one.sound.per_device != other.sound.per_device
    }

    fn copy(&self, from: &Settings, to: &mut Settings) {
        to.set_per_device(from.sound.per_device);
    }

    fn undo(&self, before: &Settings, to: &mut Settings) {
        to.undo_per_device(before);
    }
}

pub struct Content {
    outputs: Outputs,
}

impl Content {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let playback = services(cx).playback.clone();
        // The playback also notifies every second.
        cx.observe(&playback, |this, _, cx| {
            let outputs = Outputs::now(cx);
            if outputs != this.outputs {
                this.outputs = outputs;
                cx.notify();
            }
        })
        .detach();
        Self {
            outputs: Outputs::now(cx),
        }
    }

    fn output(&self, chosen: Option<Output>) -> Item {
        let missing = chosen.as_ref().and_then(|it| self.outputs.missing(it));
        let usual = self.outputs.devices.iter().find(|it| it.is_default);
        let system = SelectOption::new(common::system_output());
        let system = match usual {
            Some(usual) => system.detail(usual.name.clone()),
            None => system,
        };
        let mut choices = vec![(None, system)];
        choices.extend(self.outputs.devices.iter().map(|device| {
            let output = Output {
                id: device.id.0.clone(),
                name: device.name.clone(),
            };
            // The device may have been renamed since it was chosen.
            let output = match &chosen {
                Some(chosen) if chosen.id == output.id => chosen.clone(),
                _ => output,
            };
            (Some(output), SelectOption::new(device.name.clone()))
        }));
        if let (Some(chosen), Some(_)) = (&chosen, &missing) {
            let option = SelectOption::new(chosen.name.clone()).detail(text::output_gone());
            choices.push((Some(chosen.clone()), option));
        }
        Item::pick(
            "output",
            text::output(),
            setting!(sound.output),
            214.,
            choices,
        )
        .words(text::output_words())
        .bad(missing)
    }
}

impl Shows for Content {
    fn groups(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let sound = parts::now(cx).sound.clone();
        let follows = sound.output.is_none();
        let unplugged = Item::row("output-gone", text::unplugged(), move |_, cx| {
            value(
                if follows {
                    text::unplugged_goes_on()
                } else {
                    text::unplugged_waits()
                },
                cx,
            )
        })
        .words(text::unplugged_words());
        let per_device = Item::row("per-device", text::per_device(), |_, cx| {
            let field = Field {
                get: |settings| &settings.sound.per_device,
                set: Settings::set_per_device,
            };
            parts::switch("per-device", field, cx)
        })
        .hint(text::per_device_hint())
        .words(text::per_device_words())
        .of(PerDevice);
        let normalize = Item::switch("normalize", text::normalize(), setting!(sound.normalize))
            .hint(text::normalize_hint())
            .words(text::normalize_words());
        let volume = Item::segments(
            "volume-curve",
            text::volume_curve(),
            setting!(sound.volume_curve),
            &[
                (VolumeCurve::Linear, text::volume_curve_linear()),
                (VolumeCurve::Logarithmic, text::volume_curve_logarithmic()),
            ],
        )
        .hint(text::volume_curve_hint())
        .words(text::volume_curve_words());

        vec![
            // A reset is undone in this order, and `PerDevice` has to come before the
            // volume curve.
            Group::titled(text::group_output())
                .item(self.output(sound.output))
                .item(unplugged)
                .item(per_device),
            Group::titled(text::group_volume())
                .item(normalize)
                .item(volume),
        ]
    }
}
