//! Sound quality, the output device and crossfades between songs.

use std::sync::Arc;
use std::time::Duration;

use gpui::{App, Context, Window};
use lapis_model::{Membership, PlayState, Quality};
use lapis_player::Device;
use lapis_store::Settings;
use lapis_store::settings::{FadeCurve, Output, VolumeCurve};
use lapis_ui::SelectOption;

use super::Shows;
use super::blend::Blend;
use super::fade_art;
use super::item::{Field, Group, Item, setting};
use super::parts::{self, Framing, Picture, Slide, pictures, value};
use crate::playing::now;
use crate::playing::playback::QUALITIES;
use crate::services::services;
use crate::text::{Say, common, settings_sound as text};

/// How long the drawing takes to animate to a new setting.
const FOLLOWS: Duration = Duration::from_millis(260);

const CURVES: [(FadeCurve, Say, Say); 4] = [
    (
        FadeCurve::EqualPower,
        text::curve_equal_power,
        text::curve_equal_power_hint,
    ),
    (
        FadeCurve::Linear,
        text::curve_linear,
        text::curve_linear_hint,
    ),
    (
        FadeCurve::Smooth,
        text::curve_smooth,
        text::curve_smooth_hint,
    ),
    (
        FadeCurve::Decibel,
        text::curve_decibel,
        text::curve_decibel_hint,
    ),
];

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

pub struct Content {
    outputs: Outputs,
    seconds: Slide,
    songs: Blend<{ fade_art::NUMBERS }>,
}

impl Content {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let (playback, library) = {
            let services = services(cx);
            (services.playback.clone(), services.library.clone())
        };
        // The playback also notifies every second.
        cx.observe(&playback, |this, _, cx| {
            let outputs = Outputs::now(cx);
            if outputs != this.outputs {
                this.outputs = outputs;
                cx.notify();
            }
        })
        .detach();
        let settings = services(cx).settings.clone();
        cx.observe(&settings, |this, settings, cx| {
            this.songs.go(drawn(settings.read(cx)), cx);
            cx.notify();
        })
        .detach();
        // The available qualities depend on the membership.
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        Self {
            outputs: Outputs::now(cx),
            seconds: Slide::new(
                (0., 12., 1.),
                &[3., 6., 9.],
                setting!(crossfade.seconds),
                cx,
            ),
            songs: Blend::new(drawn(&parts::now(cx)), FOLLOWS),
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

fn drawn(settings: &Settings) -> fade_art::Shape {
    fade_art::shape(settings.crossfade.seconds, settings.crossfade.curve)
}

/// The membership a quality requires, or its bit rate, for the list of
/// qualities.
pub fn detail(quality: Quality) -> &'static str {
    match (quality, now::needs(quality)) {
        (_, Membership::Vip) => "VIP",
        (_, Membership::Svip) => "SVIP",
        (Quality::Standard, _) => "128 kbps",
        (Quality::Higher, _) => "192 kbps",
        _ => "320 kbps",
    }
}

/// The hint to show if the chosen quality requires a higher membership than the
/// account has: `svip` if it requires SVIP, otherwise `member`.
fn too_good(quality: Quality, (member, svip): (Say, Say), cx: &App) -> Option<&'static str> {
    let needs = now::needs(quality);
    (needs > now::membership(cx)).then(|| match needs {
        Membership::Svip => svip(),
        _ => member(),
    })
}

fn quality(id: &'static str, label: &'static str, field: Field<Quality>, cx: &App) -> Item {
    let has = now::membership(cx);
    let choices = QUALITIES.map(|quality| {
        let option = SelectOption::new(now::quality_name(quality))
            .detail(detail(quality))
            .disabled(now::needs(quality) > has);
        (quality, option)
    });
    Item::pick(id, label, field, 190., choices)
}

/// The items for the playback quality and the download quality.
pub fn qualities(cx: &App) -> [Item; 2] {
    let settings = parts::now(cx);
    let online = quality(
        "quality-online",
        text::online(),
        setting!(sound.quality),
        cx,
    )
    .hint(
        too_good(
            settings.sound.quality,
            (text::online_hint_no_member, text::online_hint_no_svip),
            cx,
        )
        .unwrap_or_else(|| {
            let is_member = now::membership(cx) > Membership::None;
            match services(cx).library.read(cx).user() {
                _ if is_member => "",
                Some(_) => text::online_hint_better(),
                None => text::online_hint_signed_out(),
            }
        }),
    )
    .words(text::online_words());
    let offline = quality(
        "quality-downloads",
        text::downloads(),
        setting!(downloads.quality),
        cx,
    )
    .hint(
        too_good(
            settings.downloads.quality,
            (text::downloads_hint_no_member, text::downloads_hint_no_svip),
            cx,
        )
        .unwrap_or_default(),
    )
    .words(text::downloads_words());
    [online, offline]
}

impl Shows for Content {
    fn groups(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let settings = parts::now(cx);
        let (sound, fades) = (settings.sound.clone(), settings.crossfade.clone());
        let [online, offline] = qualities(cx);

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

        let is_on = fades.seconds > 0;
        let songs = self.songs;
        let drawing = Item::block("fade-drawing", "", move |window, cx| {
            fade_art::songs(songs.sample(window, cx), is_on, cx)
        })
        .flush()
        .silent();
        let said = match fades.seconds {
            0 => text::overlap_off().to_owned(),
            seconds => text::overlap_seconds(seconds),
        };
        let seconds =
            (self.seconds.item("fade-seconds", text::overlap(), said)).words(text::overlap_words());
        let curves = Item::block("fade-curve", text::curve(), move |window, cx| {
            let choices = CURVES.map(|(curve, name, hint)| {
                let art = fade_art::curve(curve, curve == fades.curve, cx);
                Picture::new(curve, name(), art).hint(hint())
            });
            pictures(
                "fade-curve",
                Framing::Bare,
                choices,
                setting!(crossfade.curve),
                window,
                cx,
            )
        })
        .words(text::curve_words())
        .of(setting!(crossfade.curve))
        .dim(!is_on);
        let at_end = Item::switch("fade-at-end", text::at_end(), setting!(crossfade.at_end))
            .words(text::at_end_words())
            .dim(!is_on);
        let on_skip = Item::switch("fade-on-skip", text::on_skip(), setting!(crossfade.on_skip))
            .words(text::on_skip_words())
            .dim(!is_on);
        let albums = Item::switch(
            "fade-albums",
            text::keep_albums(),
            setting!(crossfade.keep_albums),
        )
        .hint(text::keep_albums_hint())
        .words(text::keep_albums_words())
        .dim(!is_on);

        vec![
            Group::titled(common::quality()).item(online).item(offline),
            Group::titled(text::group_output())
                .item(self.output(sound.output))
                .item(unplugged)
                .item(normalize)
                .item(volume),
            Group::titled(text::group_fades())
                .item(drawing)
                .item(seconds)
                .item(curves)
                .item(at_end)
                .item(on_skip)
                .item(albums),
        ]
    }

    fn entered(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.songs.jump(drawn(&parts::now(cx)));
    }
}
