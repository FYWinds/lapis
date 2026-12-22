//! How good the sound is, where it comes out, and how one song goes over into
//! the next.

use std::sync::Arc;
use std::time::Duration;

use gpui::{App, Context, Window};
use lapis_model::{Membership, PlayState, Quality};
use lapis_player::Device;
use lapis_store::Settings;
use lapis_store::settings::{FadeCurve, Output};
use lapis_ui::SelectOption;

use super::Shows;
use super::blend::Blend;
use super::fade_art;
use super::item::{Group, Item, setting};
use super::parts::{self, Framing, Picture, Slide, pick, pictures, switch, value};
use crate::now;
use crate::playback::QUALITIES;
use crate::services::services;

/// How long the drawing takes to follow.
const FOLLOWS: Duration = Duration::from_millis(260);

const CURVES: [(FadeCurve, &str, &str); 4] = [
    (FadeCurve::EqualPower, "等功率", "衔接处响度不掉"),
    (FadeCurve::Linear, "线性", "中间会轻一点"),
    (FadeCurve::Smooth, "S 曲线", "头尾慢，中间快"),
    (FadeCurve::Decibel, "按分贝", "收得快，起得晚"),
];

/// What the player says about where it plays.
#[derive(PartialEq)]
struct Outputs {
    devices: Arc<[Device]>,
    /// The one that is heard, while there is something to hear.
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

    /// What is wrong while the chosen one is not there.
    fn missing(&self, chosen: &Output) -> Option<String> {
        if self.devices.iter().any(|device| device.id.0 == chosen.id) {
            return None;
        }
        let name = &chosen.name;
        Some(match &self.heard {
            _ if self.is_paused => format!("{name}断开了，已经暂停"),
            Some(other) => format!("{name}断开了，先用{other}放着"),
            None => format!("{name}断开了"),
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
        // It also tells of every second that passes.
        cx.observe(&playback, |this, _, cx| {
            let outputs = Outputs::now(cx);
            if outputs != this.outputs {
                this.outputs = outputs;
                cx.notify();
            }
        })
        .detach();
        // What may be chosen depends on the membership.
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        Self {
            outputs: Outputs::now(cx),
            seconds: Slide::new(
                (0., 12., 1.),
                &[3., 6., 9.],
                |settings| settings.crossfade.seconds.into(),
                |settings, seconds| settings.crossfade.seconds = seconds as u8,
                cx,
            ),
            songs: Blend::new(drawn(&parts::now(cx)), FOLLOWS),
        }
    }

    fn output(&self, chosen: Option<Output>) -> Item {
        let missing = chosen.as_ref().and_then(|it| self.outputs.missing(it));
        let usual = self.outputs.devices.iter().find(|it| it.is_default);
        let system = SelectOption::new("跟随系统默认");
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
            // It may have got another name since it was chosen.
            let output = match &chosen {
                Some(chosen) if chosen.id == output.id => chosen.clone(),
                _ => output,
            };
            (Some(output), SelectOption::new(device.name.clone()))
        }));
        if let (Some(chosen), Some(_)) = (&chosen, &missing) {
            let option = SelectOption::new(chosen.name.clone()).detail("已断开");
            choices.push((Some(chosen.clone()), option));
        }
        Item::row("output", "输出设备", move |_, _| {
            pick("output", 214., choices, &chosen, |settings, output| {
                settings.sound.output = output;
            })
        })
        .words("声卡 耳机 扬声器 蓝牙")
        .of([setting!(sound.output)])
        .bad(missing)
    }
}

fn drawn(settings: &Settings) -> fade_art::Shape {
    fade_art::shape(settings.crossfade.seconds, settings.crossfade.curve)
}

/// What there is to say about a quality in the list of them.
fn detail(quality: Quality) -> &'static str {
    match (quality, now::needs(quality)) {
        (_, Membership::Vip) => "VIP",
        (_, Membership::Svip) => "SVIP",
        (Quality::Standard, _) => "128 kbps",
        (Quality::Higher, _) => "192 kbps",
        _ => "320 kbps",
    }
}

/// Says so while the account gets less than what is chosen.
fn too_good(quality: Quality, verb: &str, cx: &App) -> Option<String> {
    let needs = now::needs(quality);
    let whose = match needs {
        Membership::Svip => " SVIP ",
        _ => "会员",
    };
    (needs > now::membership(cx)).then(|| format!("没有{whose}时按极高{verb}"))
}

fn quality(
    id: &'static str,
    label: &'static str,
    chosen: Quality,
    set: fn(&mut Settings, Quality),
    cx: &App,
) -> Item {
    let has = now::membership(cx);
    let choices = QUALITIES.map(|quality| {
        let option = SelectOption::new(now::quality_name(quality))
            .detail(detail(quality))
            .disabled(now::needs(quality) > has);
        (quality, option)
    });
    Item::row(id, label, move |_, _| pick(id, 190., choices, &chosen, set))
}

impl Shows for Content {
    fn groups(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let settings = parts::now(cx);
        let (sound, fades) = (settings.sound.clone(), settings.crossfade.clone());

        let wanted = sound.quality;
        let online = quality(
            "quality-online",
            "在线播放",
            wanted,
            |settings, quality| settings.sound.quality = quality,
            cx,
        )
        .hint(too_good(wanted, "播放", cx).unwrap_or_else(|| {
            let is_member = now::membership(cx) > Membership::None;
            match services(cx).library.read(cx).user() {
                _ if is_member => "",
                Some(_) => "开了会员才能选无损和更高的",
                None => "登录后，会员能选更高的",
            }
            .to_owned()
        }))
        .words("音质 无损 码率 会员 VIP")
        .of([setting!(sound.quality)]);
        let wanted = settings.downloads.quality;
        let offline = quality(
            "quality-downloads",
            "下载",
            wanted,
            |settings, quality| settings.downloads.quality = quality,
            cx,
        )
        .hint(too_good(wanted, "下载", cx).unwrap_or_default())
        .words("音质 下载音质 无损 码率 会员 VIP")
        .of([setting!(downloads.quality)]);

        let follows = sound.output.is_none();
        let unplugged = Item::row("output-gone", "设备断开时", move |_, cx| {
            value(
                if follows {
                    "换到新的默认设备，继续播放"
                } else {
                    "暂停，接上后自动切回来"
                },
                cx,
            )
        })
        .words("拔掉 耳机 蓝牙 断开 暂停");
        let normalize = Item::row("normalize", "响度均衡", move |_, _| {
            switch("normalize", sound.normalize, |settings, on| {
                settings.sound.normalize = on;
            })
        })
        .hint("每首歌听起来差不多响，不用来回调音量")
        .words("音量平衡 标准化 忽大忽小")
        .of([setting!(sound.normalize)]);

        self.songs.go(drawn(&settings), cx);
        let is_on = fades.seconds > 0;
        let songs = self.songs;
        let drawing = Item::block("fade-drawing", "", move |window, cx| {
            fade_art::songs(songs.sample(window, cx), is_on, cx)
        })
        .flush()
        .silent();
        let seconds = Item::row(
            "fade-seconds",
            "重叠多久",
            self.seconds.draw(match fades.seconds {
                0 => "关".to_owned(),
                seconds => format!("{seconds} 秒"),
            }),
        )
        .words("淡入淡出 交叉淡化 过渡 crossfade 秒")
        .of([setting!(crossfade.seconds)]);
        let curves = Item::block("fade-curve", "音量曲线", move |window, cx| {
            let choices = CURVES.map(|(curve, name, hint)| {
                let art = fade_art::curve(curve, curve == fades.curve, cx);
                Picture::new(curve, name, art).hint(hint)
            });
            pictures(
                "fade-curve",
                Framing::Bare,
                choices,
                fades.curve,
                |settings, curve| settings.crossfade.curve = curve,
                window,
                cx,
            )
        })
        .words("淡入淡出 线性 等功率 分贝 S 曲线")
        .of([setting!(crossfade.curve)])
        .dim(!is_on);
        let at_end = Item::row("fade-at-end", "自动放到下一首时", move |_, _| {
            switch("fade-at-end", fades.at_end, |settings, on| {
                settings.crossfade.at_end = on;
            })
        })
        .words("淡入淡出 自动切歌")
        .of([setting!(crossfade.at_end)])
        .dim(!is_on);
        let on_skip = Item::row("fade-on-skip", "自己切歌时", move |_, _| {
            switch("fade-on-skip", fades.on_skip, |settings, on| {
                settings.crossfade.on_skip = on;
            })
        })
        .words("淡入淡出 手动切歌")
        .of([setting!(crossfade.on_skip)])
        .dim(!is_on);
        let albums = Item::row(
            "fade-albums",
            "同一张专辑连着放时不重叠",
            move |_, _| {
                switch("fade-albums", fades.keep_albums, |settings, on| {
                    settings.crossfade.keep_albums = on;
                })
            },
        )
        .hint("曲目之间直接接上，不留空隙")
        .words("淡入淡出 无缝 现场 gapless")
        .of([setting!(crossfade.keep_albums)])
        .dim(!is_on);

        vec![
            Group::titled("音质").item(online).item(offline),
            Group::titled("输出")
                .item(self.output(sound.output))
                .item(unplugged)
                .item(normalize),
            Group::titled("淡入淡出")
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
