//! The window beside the text: the strip of controls and the panels that open
//! from it, or the way out of the lock.

use std::time::Duration;

use gpui::{
    AnyElement, App, Bounds, BoxShadow, Context, Div, Effect, Entity, FontWeight, Hsla,
    IntoElement, Pixels, Render, SharedString, Size, Subscription, Task, TextRun, Window, black,
    canvas, div, linear_color_stop, linear_gradient, point, prelude::*, px, rgb, size, with_effect,
};
use gpui_base::{Easing, Transition, transition};
use lapis_model::{PlayState, Track};
use lapis_store::settings::{DesktopAlignment, LyricColor, LyricDirection, SecondLine};
use lapis_ui::{ActiveTheme, Icon, IconName, LyricStyle, LyricText, Palette, Segmented, motion};

use super::{
    DesktopLyrics,
    hover::Shown,
    ink::{self, Ground, Ink},
    place::{self, STRIP, Tools},
};
use crate::{desktop, lyrics::CurrentLyrics, now::Now, services::services};

const APPEAR: Duration = Duration::from_millis(150);
const TIP_DELAY: Duration = Duration::from_millis(520);
/// How long it stays said what a press did.
const TIP_FLASH: Duration = Duration::from_millis(1300);
const TIP: f32 = 28.;
/// A press on one of the letters.
const STEP: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Back,
    Play,
    On,
    Retry,
    Smaller,
    Larger,
    Colors,
    Lines,
    Lock,
    Close,
}

/// How the controls are lined up: where each begins and how long it is.
pub struct Strip {
    keys: Vec<(Key, f32, f32)>,
    /// Lines between them.
    rules: [f32; 2],
    pub length: f32,
}

impl Strip {
    pub fn new(has_retry: bool) -> Self {
        const SIDE: f32 = 32.;
        const APART: f32 = 2.;
        const EDGE: f32 = 4.;
        let mut strip = Self {
            keys: Vec::with_capacity(10),
            rules: [0.; 2],
            length: EDGE,
        };
        let mut add = |keys: &[Key]| {
            for &key in keys {
                let side = if key == Key::Play { 34. } else { SIDE };
                strip.keys.push((key, strip.length, side));
                strip.length += side + APART;
            }
            let rule = strip.length + EDGE;
            strip.length = rule + 1. + EDGE + APART;
            rule
        };
        let first = add(&[Key::Back, Key::Play, Key::On]);
        let looks = [
            Key::Retry,
            Key::Smaller,
            Key::Larger,
            Key::Colors,
            Key::Lines,
        ];
        let second = add(if has_retry { &looks } else { &looks[1..] });
        let last = add(&[Key::Lock, Key::Close]);
        strip.rules = [first, second];
        // After the last one there is only the edge.
        strip.length = last - APART;
        strip
    }

    /// Where a control is in the window, if it is there.
    pub fn key(&self, key: Key, tools: &Tools, is_vertical: bool) -> Option<Bounds<Pixels>> {
        let (_, start, side) = self.keys.iter().find(|(own, ..)| *own == key)?;
        Some(self.at(*start, *side, *side, tools, is_vertical))
    }

    fn at(
        &self,
        start: f32,
        long: f32,
        wide: f32,
        tools: &Tools,
        is_vertical: bool,
    ) -> Bounds<Pixels> {
        let aside = (STRIP - wide) / 2.;
        let (offset, size) = if is_vertical {
            (point(px(aside), px(start)), size(px(wide), px(long)))
        } else {
            (point(px(start), px(aside)), size(px(long), px(wide)))
        };
        Bounds::new(tools.strip.origin + offset, size)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    Colors,
    Lines,
}

impl Panel {
    pub fn key(self) -> Key {
        match self {
            Self::Colors => Key::Colors,
            Self::Lines => Key::Lines,
        }
    }

    pub fn size(self, has_hint: bool) -> Size<Pixels> {
        match self {
            Self::Colors => size(px(272.), px(148.)),
            Self::Lines => size(px(322.), px(if has_hint { 156. } else { 132. })),
        }
    }
}

pub fn unlock_size(tells: bool) -> Size<Pixels> {
    size(px(if tells { 212. } else { 72. }), px(34.))
}

/// Why the second line is not what was chosen for it.
pub fn hint(desk: &DesktopLyrics, cx: &App) -> Option<&'static str> {
    let sheet = services(cx).lyrics.read(cx).sheet()?;
    match desk.look().second_line {
        SecondLine::Translation if !sheet.has_translation() => Some("这首歌没有翻译，显示下一句"),
        SecondLine::Romanization if !sheet.has_romanization() => Some("这首歌没有音译，显示下一句"),
        _ => None,
    }
}

struct Tip {
    key: Key,
    text: SharedString,
    /// It says what a press did, for a moment and wherever the pointer goes.
    is_flash: bool,
}

pub struct ToolsView {
    desk: Entity<DesktopLyrics>,
    tip: Option<Tip>,
    waiting: Task<()>,
    /// What is drawn while it leaves.
    panel: Panel,
    tells: bool,
    _watching: [Subscription; 3],
}

/// What a control shows and says.
struct Face {
    icon: Option<IconName>,
    size: f32,
    tip: SharedString,
    is_off: bool,
}

impl ToolsView {
    pub fn new(desk: &Entity<DesktopLyrics>, cx: &mut Context<Self>) -> Self {
        let (playback, lyrics) = {
            let services = services(cx);
            (services.playback.clone(), services.lyrics.clone())
        };
        Self {
            _watching: [
                cx.observe(desk, |this, desk, cx| {
                    if desk.read(cx).tip.is_none() {
                        this.tip = None;
                    }
                    cx.notify();
                }),
                cx.observe(&playback, |_, _, cx| cx.notify()),
                cx.observe(&lyrics, |_, _, cx| cx.notify()),
            ],
            desk: desk.clone(),
            tip: None,
            waiting: Task::ready(()),
            panel: Panel::Colors,
            tells: false,
        }
    }

    // What the controls say.

    fn say(&mut self, key: Key, text: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let theme = cx.theme();
        let run = TextRun {
            len: text.len(),
            font: theme.font(),
            color: theme.text,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = (window.text_system()).shape_line(text.clone(), theme.text_small, &[run], None);
        let size = size((line.width() + px(20.)).ceil(), px(TIP));
        self.desk
            .update(cx, |desk, cx| desk.set_tip(Some((key, size)), cx));
        self.tip = Some(Tip {
            key,
            text,
            is_flash: false,
        });
        cx.notify();
    }

    fn hush(&mut self, cx: &mut Context<Self>) {
        self.waiting = Task::ready(());
        if self.tip.take().is_some() {
            self.desk.update(cx, |desk, cx| desk.set_tip(None, cx));
            cx.notify();
        }
    }

    fn point(
        &mut self,
        key: Key,
        text: SharedString,
        is_over: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tip.as_ref().is_some_and(|tip| tip.is_flash) {
            return;
        }
        if !is_over {
            // Another one may have taken over already.
            if self.tip.as_ref().is_none_or(|tip| tip.key == key) {
                self.hush(cx);
            }
            return;
        }
        self.hush(cx);
        if self.desk.read(cx).panel.is_some() {
            return;
        }
        self.waiting = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(TIP_DELAY).await;
            let _ = this.update_in(cx, |this, window, cx| this.say(key, text, window, cx));
        });
    }

    /// Says for a moment what a press did.
    fn flash(&mut self, key: Key, text: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.say(key, text, window, cx);
        self.tip.iter_mut().for_each(|tip| tip.is_flash = true);
        self.waiting = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TIP_FLASH).await;
            let _ = this.update(cx, |this, cx| {
                if this.tip.take().is_some() {
                    this.desk.update(cx, |desk, cx| desk.set_tip(None, cx));
                    cx.notify();
                }
            });
        });
    }

    // What they do.

    fn act(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) {
        self.hush(cx);
        let panel = match key {
            Key::Colors => Some(Panel::Colors),
            Key::Lines => Some(Panel::Lines),
            _ => None,
        };
        let desk = self.desk.clone();
        if let Some(panel) = panel {
            self.panel = panel;
            return desk.update(cx, |desk, cx| desk.toggle_panel(panel, cx));
        }
        desk.update(cx, |desk, cx| desk.close_panel(cx));
        match key {
            Key::Back => desktop::press(1, cx),
            Key::Play => desktop::press(2, cx),
            Key::On => desktop::press(3, cx),
            Key::Retry => {
                let lyrics = services(cx).lyrics.clone();
                lyrics.update(cx, CurrentLyrics::retry);
            }
            Key::Smaller | Key::Larger => {
                let size = desk.read(cx).look().size;
                let size = if key == Key::Larger {
                    (size + STEP).min(place::LARGEST)
                } else {
                    size.saturating_sub(STEP).max(place::SMALLEST)
                };
                desk.read(cx).change(|look| look.size = size, cx);
                self.flash(key, format!("字号 {size}").into(), window, cx);
            }
            Key::Lock => desk.read(cx).change(|look| look.locked = true, cx),
            Key::Close => desk.read(cx).change(|look| look.shown = false, cx),
            Key::Colors | Key::Lines => {}
        }
    }

    fn face(&self, key: Key, cx: &App) -> Face {
        let playback = services(cx).playback.read(cx);
        let snapshot = playback.snapshot();
        let track = playback.track();
        let is_episode = matches!(track, Some(Track::Episode(_)));
        let queue = &snapshot.queue;
        let is_idle = track.is_none();
        let (icon, size, tip, is_off) = match key {
            Key::Back if is_episode => (IconName::Rewind, 17., "退 15 秒", is_idle),
            Key::Back if queue.is_roaming() => (IconName::ThumbsDown, 16., "不喜欢", is_idle),
            Key::Back => (IconName::SkipBackFilled, 18., "上一首", is_idle),
            Key::Play if matches!(snapshot.state, PlayState::Failed(_)) => {
                (IconName::PlayFilled, 19., "再试一次", false)
            }
            Key::Play if playback.is_playing() => (IconName::PauseFilled, 19., "暂停", is_idle),
            Key::Play => (IconName::PlayFilled, 19., "播放", is_idle),
            Key::On if is_episode => (IconName::FastForward, 17., "进 15 秒", is_idle),
            Key::On => {
                let is_waiting = queue.is_roaming() && queue.roam().is_waiting();
                let icon = IconName::SkipForwardFilled;
                (icon, 18., "下一首", is_idle || is_waiting)
            }
            Key::Retry => (IconName::RotateCw, 16., "重新加载歌词", false),
            Key::Smaller | Key::Larger => {
                let is_larger = key == Key::Larger;
                return Face {
                    icon: None,
                    size: if is_larger { 18. } else { 13. },
                    tip: if is_larger { "大一点" } else { "小一点" }.into(),
                    is_off: false,
                };
            }
            Key::Colors => (IconName::Palette, 17., "颜色", false),
            Key::Lines => (IconName::Sliders, 17., "第二行、方向、对齐", false),
            Key::Lock => (IconName::Lock, 17., "锁定，鼠标穿过歌词", false),
            Key::Close => (IconName::X, 17., "关闭桌面歌词", false),
        };
        Face {
            icon: Some(icon),
            size,
            tip: tip.into(),
            is_off,
        }
    }

    // Drawing.

    fn key(
        &self,
        key: Key,
        bounds: Bounds<Pixels>,
        ground: &Ground,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        const GROUP: &str = "key";
        let Face {
            icon,
            size,
            tip,
            is_off,
        } = self.face(key, cx);
        let is_held = (self.desk.read(cx).panel).is_some_and(|panel| panel.key() == key);
        let is_skip = matches!(key, Key::Back | Key::Play | Key::On);
        let color = if is_skip {
            ground.text
        } else {
            ground.ink(0.78)
        };
        let (clear, hover, pressed) = (ground.text, ground.hover(), ground.pressed());
        let face = match icon {
            Some(icon) => Icon::new(icon)
                .size(px(size))
                .color(color)
                .hovered(GROUP, clear)
                .into_any_element(),
            None => div()
                .text_size(px(size))
                .font_weight(FontWeight::SEMIBOLD)
                .line_height(gpui::relative(1.))
                .text_color(color)
                .group_hover(GROUP, move |style| style.text_color(clear))
                .child("A")
                .into_any_element(),
        };
        put(div().id(key as usize), bounds)
            .group(GROUP)
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .when(is_held, |button| button.bg(pressed))
            .when(is_off, |button| button.opacity(0.35))
            .when(!is_off, |button| {
                button
                    .hover(move |style| style.bg(hover))
                    .active(move |style| style.bg(pressed))
                    .on_click(cx.listener(move |this, _, window, cx| this.act(key, window, cx)))
            })
            .on_hover(cx.listener(move |this, is_over, window, cx| {
                this.point(key, tip.clone(), *is_over, window, cx);
            }))
            .child(face)
            .into_any_element()
    }

    fn strip(&self, ground: &Ground, cx: &mut Context<Self>) -> Div {
        let (tools, is_vertical, has_retry) = {
            let desk = self.desk.read(cx);
            (desk.tools, desk.is_vertical(), desk.has_retry)
        };
        let strip = Strip::new(has_retry);
        let keys: Vec<_> = (strip.keys.iter())
            .map(|&(key, start, side)| {
                let bounds = strip.at(start, side, side, &tools, is_vertical);
                self.key(key, bounds, ground, cx)
            })
            .collect();
        let rules = strip.rules.map(|rule| {
            let bounds = strip.at(rule, 1., 16., &tools, is_vertical);
            put(div(), bounds).bg(ground.ink(0.16))
        });
        div()
            .absolute()
            .inset_0()
            .child(plate(tools.strip, ground))
            .children(rules)
            .children(keys)
    }

    fn unlock(&self, tells: bool, ground: &Ground, cx: &mut Context<Self>) -> Div {
        let bounds = self.desk.read(cx).tools.instead(unlock_size(tells));
        let hover = ground.hover();
        put(div(), bounds)
            .child(plate(
                Bounds::new(point(px(0.), px(0.)), bounds.size),
                ground,
            ))
            .child(
                div()
                    .id("unlock")
                    .relative()
                    .size_full()
                    .rounded_full()
                    .hover(move |style| style.bg(hover))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.desk.read(cx).change(|look| look.locked = false, cx);
                    }))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(7.))
                    .text_size(cx.theme().text_small)
                    .text_color(ground.text)
                    .child(
                        Icon::new(IconName::LockOpen)
                            .size(px(15.))
                            .color(ground.text),
                    )
                    .when(tells, |button| {
                        button.child(
                            div()
                                .text_color(ground.ink(0.8))
                                .child("已锁定，点得到歌词后面"),
                        )
                    })
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("解锁")),
            )
    }

    fn panel(&self, panel: Panel, cx: &mut Context<Self>) -> Div {
        let bounds = self.desk.read(cx).panel_bounds(panel, cx);
        let content = match panel {
            Panel::Colors => self.colors(cx).into_any_element(),
            Panel::Lines => self.choices(cx).into_any_element(),
        };
        let theme = cx.theme();
        put(div(), bounds)
            .occlude()
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(theme.border_strong)
            .bg(theme.floating)
            .shadow(shadow())
            .child(content)
    }

    fn colors(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let chosen = self.desk.read(cx).look().color;
        let cover = Now::get(cx).and_then(|now| now.palette(cx));
        let theme = cx.theme();
        let (hover, pressed, radius) = (theme.hover, theme.pressed, theme.radius_md);
        let (caption, text, dim) = (theme.text_caption, theme.text, theme.ink(0.78));
        let cells: Vec<_> = (LyricColor::ALL.iter())
            .map(|&color| {
                div()
                    .id(ink::name(color))
                    .w(px(60.))
                    .h(px(62.))
                    .pt(px(6.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.))
                    .rounded(radius)
                    .cursor_pointer()
                    .text_size(caption)
                    .text_color(if color == chosen { text } else { dim })
                    .when(color == chosen, |cell| cell.bg(pressed))
                    .when(color != chosen, |cell| {
                        cell.hover(move |style| style.bg(hover))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.desk.read(cx).change(|look| look.color = color, cx);
                    }))
                    .child(swatch(color, cover, cx))
                    .child(ink::name(color))
            })
            .collect();
        div()
            .p(px(9.))
            .flex()
            .flex_wrap()
            .gap(px(4.))
            .children(cells)
    }

    fn choices(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (second, direction, alignment, hint) = {
            let desk = self.desk.read(cx);
            let look = desk.look();
            (
                look.second_line,
                look.direction,
                look.alignment,
                hint(desk, cx),
            )
        };
        const SECONDS: [(SecondLine, &str); 4] = [
            (SecondLine::None, "不显示"),
            (SecondLine::Next, "下一句"),
            (SecondLine::Translation, "翻译"),
            (SecondLine::Romanization, "音译"),
        ];
        const DIRECTIONS: [(LyricDirection, &str); 2] = [
            (LyricDirection::Horizontal, "横排"),
            (LyricDirection::Vertical, "竖排"),
        ];
        let is_vertical = direction == LyricDirection::Vertical;
        let alignments = [
            (
                DesktopAlignment::Start,
                if is_vertical { "靠上" } else { "居左" },
            ),
            (DesktopAlignment::Center, "居中"),
            (
                DesktopAlignment::End,
                if is_vertical { "靠下" } else { "居右" },
            ),
        ];
        let desk = self.desk.clone();
        let second = chooser("second", &SECONDS, second, {
            let desk = desk.clone();
            move |second, cx| desk.read(cx).change(|look| look.second_line = second, cx)
        });
        let direction = chooser("direction", &DIRECTIONS, direction, {
            let desk = desk.clone();
            move |direction, cx| desk.read(cx).change(|look| look.direction = direction, cx)
        });
        let alignment = chooser("alignment", &alignments, alignment, move |alignment, cx| {
            desk.read(cx).change(|look| look.alignment = alignment, cx);
        });
        let theme = cx.theme();
        let row = |name: &'static str, control: Segmented| {
            div()
                .flex()
                .items_center()
                .gap(px(14.))
                .child(
                    div()
                        .w(px(40.))
                        .text_size(theme.text_small)
                        .text_color(theme.text_secondary)
                        .child(name),
                )
                .child(control)
        };
        div()
            .size_full()
            .pt(px(13.))
            .pl(px(15.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(row("第二行", second))
            .children(hint.map(|hint| {
                div()
                    .mt(px(-4.))
                    .ml(px(54.))
                    .h(px(18.))
                    .text_size(theme.text_caption)
                    .text_color(theme.text_secondary)
                    .child(hint)
            }))
            .child(row("方向", direction))
            .child(row("对齐", alignment))
    }

    fn tip(&self, cx: &App) -> Option<Div> {
        let (tip, bounds) = (self.tip.as_ref()?, self.desk.read(cx).tip_bounds()?);
        let theme = cx.theme();
        Some(
            put(div(), bounds)
                .rounded(theme.radius_md)
                .border_1()
                .border_color(theme.border_strong)
                .bg(theme.floating)
                .shadow(shadow())
                .flex()
                .items_center()
                .justify_center()
                .text_size(theme.text_small)
                .whitespace_nowrap()
                .child(tip.text.clone()),
        )
    }
}

/// Exactly there in its parent.
fn put<E: Styled>(element: E, bounds: Bounds<Pixels>) -> E {
    element
        .absolute()
        .left(bounds.left())
        .top(bounds.top())
        .w(bounds.size.width)
        .h(bounds.size.height)
}

/// Small enough for the room that is left around things in this window.
fn shadow() -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: black().opacity(0.24),
        offset: point(px(0.), px(2.)),
        blur_radius: px(6.),
        spread_radius: px(0.),
        inset: false,
    }]
}

fn plate(bounds: Bounds<Pixels>, ground: &Ground) -> Div {
    put(div(), bounds)
        .occlude()
        .rounded_full()
        .border_1()
        .border_color(ground.ink(0.14))
        .bg(ground.color)
}

/// A row of choices for one thing.
fn chooser<T: Copy + PartialEq + 'static>(
    id: &'static str,
    options: &[(T, &'static str)],
    chosen: T,
    choose: impl Fn(T, &mut App) + 'static,
) -> Segmented {
    let at = options.iter().position(|(option, _)| *option == chosen);
    let values: Vec<T> = options.iter().map(|(option, _)| *option).collect();
    Segmented::new(id, at.unwrap_or(0))
        .items(options.iter().map(|(_, name)| *name))
        .on_change(move |at, _, cx| choose(values[at], cx))
}

/// The colour on a ground that is half dark and half light: it has to hold on
/// both.
fn swatch(color: LyricColor, cover: Option<Palette>, cx: &App) -> impl IntoElement + use<> {
    const SIZE: Pixels = px(17.);
    let ink = Ink::new(color, cover.as_ref());
    let mut font = cx.theme().font();
    font.weight = FontWeight::BOLD;
    let [dark, light] = [0x26262e, 0xe9e9ee].map(|half| Hsla::from(rgb(half)));
    let letter = canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            let style = LyricStyle {
                font,
                size: SIZE,
                line_height: 1.4,
                wrap: None,
                vertical: false,
            };
            let text = LyricText::new("词", &[], &style, window);
            let room = bounds.size - text.size();
            let at = bounds.origin + point(room.width / 2., room.height / 2.);
            text.paint_halo(at, &ink.halo(SIZE, false, true), window);
            text.paint(at, ink.lit, window);
        },
    );
    div()
        .flex_none()
        .w(px(34.))
        .h(px(30.))
        .rounded(cx.theme().radius_sm)
        .bg(linear_gradient(
            90.,
            linear_color_stop(dark, 0.5),
            linear_color_stop(light, 0.5),
        ))
        .child(letter.size_full())
}

impl Render for ToolsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (shown, panel, color) = {
            let desk = self.desk.read(cx);
            (desk.shown(), desk.panel, desk.look().color)
        };
        if let Shown::Unlock { tells } = shown {
            self.tells = tells;
        }
        if let Some(panel) = panel {
            self.panel = panel;
        }
        let mut amount = |id: &'static str, on: bool, cx: &mut Context<Self>| {
            let appear = Transition::new(motion::paced(APPEAR)).easing(Easing::EaseOut);
            transition(id, if on { 1. } else { 0. }, appear, window, cx)
        };
        let strip = amount("strip", shown == Shown::Controls, cx);
        let unlock = amount("unlock", matches!(shown, Shown::Unlock { .. }), cx);
        let open = amount("panel", panel.is_some(), cx);
        // The tone alone, which no cover changes.
        let ground = Ground::under(&Ink::new(color, None));
        let faded = |amount: f32, part: AnyElement| {
            let layer = div().absolute().inset_0().child(part);
            with_effect(layer, Effect::new().opacity(amount))
        };
        let controls = (strip > 0.).then(|| {
            let part = self.strip(&ground, cx).into_any_element();
            faded(strip, part)
        });
        let way_back = (unlock > 0.).then(|| {
            let part = self.unlock(self.tells, &ground, cx).into_any_element();
            faded(unlock, part)
        });
        let panel = (open > 0.).then(|| {
            let part = self.panel(self.panel, cx).into_any_element();
            faded(open, part)
        });
        let tip = self.tip(cx);
        let theme = cx.theme();
        div()
            .relative()
            .size_full()
            .font(theme.font())
            .text_size(theme.text_body)
            .text_color(theme.text)
            .children(controls)
            .children(way_back)
            .children(panel)
            .children(tip)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_strip_has_the_length_of_what_is_on_it() {
        let usual = Strip::new(false);
        assert_eq!((usual.keys.len(), usual.length), (9, 336.));
        let failed = Strip::new(true);
        assert_eq!((failed.keys.len(), failed.length), (10, 370.));
        for strip in [usual, failed] {
            let (_, start, side) = strip.keys[strip.keys.len() - 1];
            assert_eq!(start + side + 4., strip.length);
            for pair in strip.keys.windows(2) {
                assert!(pair[0].1 + pair[0].2 < pair[1].1);
            }
        }
    }
}
