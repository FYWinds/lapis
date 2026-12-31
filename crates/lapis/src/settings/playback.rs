//! The playback quality, how songs are added to the queue, crossfades, and what
//! happens while other programs play sound.

use std::rc::Rc;
use std::time::Duration;

use gpui::{App, Context, Window};
use lapis_store::Settings;
use lapis_store::settings::{FadeCurve, HeartbeatPick, OtherSound, PlayNext, Shuffle};

use super::blend::Blend;
use super::fade_art;
use super::item::{Group, Item, setting};
use super::parts::{self, Framing, Picture, Slide, button, pictures, value};
use super::{Shows, quality};
use crate::services::services;
use crate::text::{Say, common, settings_playback as text};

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

pub struct Content {
    seconds: Slide,
    songs: Blend<{ fade_art::NUMBERS }>,
}

impl Content {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let (settings, library) = {
            let services = services(cx);
            (services.settings.clone(), services.library.clone())
        };
        cx.observe(&settings, |this, settings, cx| {
            this.songs.go(drawn(settings.read(cx)), cx);
            cx.notify();
        })
        .detach();
        // The available qualities depend on the membership.
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        Self {
            seconds: Slide::new(
                (0., 12., 1.),
                &[3., 6., 9.],
                setting!(crossfade.seconds),
                cx,
            ),
            songs: Blend::new(drawn(&parts::now(cx)), FOLLOWS),
        }
    }

    fn fades(&self, cx: &App) -> Group {
        let fades = parts::now(cx).crossfade.clone();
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

        Group::titled(text::group_fades())
            .item(drawing)
            .item(seconds)
            .item(curves)
            .item(at_end)
            .item(on_skip)
            .item(albums)
    }
}

fn drawn(settings: &Settings) -> fade_art::Shape {
    fade_art::shape(settings.crossfade.seconds, settings.crossfade.curve)
}

/// What happens to the queue when songs are added or chosen.
fn queue(cx: &App) -> Group {
    let now = parts::now(cx).playback.clone();
    let queue = Item::segments(
        "play-next",
        text::play_next(),
        setting!(playback.play_next),
        &[
            (PlayNext::Next, text::play_next_front()),
            (PlayNext::Line, text::play_next_line()),
        ],
    )
    .hint(match now.play_next {
        PlayNext::Next => text::play_next_hint_front(),
        PlayNext::Line => text::play_next_hint_line(),
    })
    .words(text::play_next_words());

    let shuffle = Item::segments(
        "shuffle",
        text::shuffle(),
        setting!(playback.shuffle),
        &[
            (Shuffle::Varied, text::shuffle_varied()),
            (Shuffle::Random, text::shuffle_random()),
        ],
    )
    .hint(match now.shuffle {
        Shuffle::Varied => text::shuffle_hint_varied(),
        Shuffle::Random => text::shuffle_hint_random(),
    })
    .words(text::shuffle_words());

    let heartbeat = Item::segments(
        "heartbeat-pick",
        text::heartbeat_pick(),
        setting!(playback.heartbeat_pick),
        &[
            (HeartbeatPick::Replace, text::heartbeat_pick_replace()),
            (HeartbeatPick::CutIn, text::heartbeat_pick_cut_in()),
            (HeartbeatPick::Restart, text::heartbeat_pick_restart()),
        ],
    )
    .hint(match now.heartbeat_pick {
        HeartbeatPick::Replace => text::heartbeat_pick_hint_replace(),
        HeartbeatPick::CutIn => text::heartbeat_pick_hint_cut_in(),
        HeartbeatPick::Restart => text::heartbeat_pick_hint_restart(),
    })
    .words(text::heartbeat_pick_words());
    Group::titled(common::queue())
        .item(queue)
        .item(shuffle)
        .item(heartbeat)
}

fn timer() -> Group {
    let fades = Item::switch(
        "timer-fades",
        text::timer_fades(),
        setting!(playback.timer_fades),
    )
    .hint(text::timer_fades_hint())
    .words(text::timer_fades_words());
    Group::titled(common::sleep_timer()).item(fades)
}

fn other_programs(cx: &App) -> Group {
    let now = parts::now(cx).playback.clone();
    let other_sound = Item::segments(
        "other-sound",
        text::other_sound(),
        setting!(playback.other_sound),
        &[
            (OtherSound::Ignore, text::other_sound_ignore()),
            (OtherSound::Lower, text::other_sound_lower()),
            (OtherSound::Pause, common::pause()),
        ],
    )
    .hint(match now.other_sound {
        OtherSound::Ignore => text::other_sound_hint_ignore(),
        OtherSound::Lower => text::other_sound_hint_lower(),
        OtherSound::Pause => text::other_sound_hint_pause(),
    })
    .words(text::other_sound_words());
    let group = Group::titled(text::group_other_programs()).item(other_sound);
    if now.other_sound == OtherSound::Ignore {
        return group;
    }
    let count = now.ignored_programs.len();
    let ignored = Item::row("ignored-programs", text::ignored(), move |_, cx| {
        value(
            match count {
                0 => text::ignored_none().to_owned(),
                count => text::ignored_count(count),
            },
            cx,
        )
    })
    .hint(if count == 0 {
        text::ignored_hint_none()
    } else {
        text::ignored_hint()
    })
    .words(text::ignored_words())
    .of(setting!(playback.ignored_programs));
    let programs = now.ignored_programs.into_iter().map(|program| {
        let id = format!("ignored-{}", program.file);
        let (name, file) = (program.name.clone(), program.file.clone());
        let remove = move |_: &mut Window, _: &mut App| {
            button("remove", common::remove(), move |_, cx| {
                parts::change(cx, |settings| {
                    let programs = &mut settings.playback.ignored_programs;
                    programs.retain(|it| *it != program);
                });
            })
        };
        Item::row(id, name, remove).hint(file).low().silent()
    });
    programs.fold(group.item(ignored), Group::item)
}

impl Shows for Content {
    fn groups(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        vec![
            Group::titled(common::quality()).item(quality::online(cx)),
            queue(cx),
            other_programs(cx),
            self.fades(cx),
            timer(),
        ]
    }

    /// Without the ignored programs, their setting belongs to the item that
    /// decides whether they are shown.
    fn all_groups(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let mut groups = self.groups(window, cx);
        if parts::now(cx).playback.other_sound == OtherSound::Ignore {
            let mut items = groups.iter_mut().flat_map(|group| &mut group.items);
            if let Some(item) = items.find(|item| item.id == "other-sound") {
                item.settings
                    .push(Rc::new(setting!(playback.ignored_programs)));
            }
        }
        groups
    }

    fn entered(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.songs.jump(drawn(&parts::now(cx)));
    }
}
