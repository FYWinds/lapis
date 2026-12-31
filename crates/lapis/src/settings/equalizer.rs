//! The equalizer: ten bands that are adjusted on a curve, and named presets.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, App, Bounds, Context, CursorStyle, DispatchPhase, Div, ElementId, Entity,
    FocusHandle, Focusable as _, FontWeight, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Role, SharedString, WeakEntity,
    Window, canvas, div, point, prelude::*, px, relative,
};
use gpui_base::{spring, transition};
use lapis_store::{
    Settings,
    settings::{BANDS, Equalizer, Gains, MAX_BAND_GAIN, Preset},
};
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, Chip, Dialog, InputState, TextField, Toast, focus, format,
    hide_tip, motion, point_tip, toast,
};

use super::Shows;
use super::blend::Blend;
use super::eq_plot;
use super::item::{Group, Item, Setting, setting};
use super::parts::{self, button, change, switch};
use crate::services::services;
use crate::text::{Say, common, settings_equalizer as text};

const NAMES: [&str; BANDS] = [
    "31", "62", "125", "250", "500", "1k", "2k", "4k", "8k", "16k",
];
const PRESETS: [(Say, [f32; BANDS]); 9] = [
    (text::preset_flat, [0.; BANDS]),
    (
        text::preset_bass,
        [7., 6.5, 5., 2.5, 0.5, 0., 0., 0., 0.5, 1.],
    ),
    (
        text::preset_vocal,
        [-3., -2.5, -1.5, 1., 3.5, 4.5, 4., 2.5, 1., -0.5],
    ),
    (
        text::preset_treble,
        [0., 0., 0., 0., 0., 0.5, 2., 4., 5.5, 6.],
    ),
    (
        text::preset_warm,
        [2., 3., 3.5, 2.5, 1., 0., -1., -1.5, -2., -2.5],
    ),
    (
        text::preset_rock,
        [5., 4., 2.5, 0.5, -1.5, -1., 1.5, 3.5, 4.5, 5.],
    ),
    (
        text::preset_electronic,
        [6., 5., 2., 0., -2., 1., 0.5, 2., 4.5, 5.5],
    ),
    (
        text::preset_classical,
        [3.5, 3., 2., 1., -0.5, -0.5, 0., 1.5, 3., 3.5],
    ),
    (
        text::preset_late_night,
        [-5., -4., -2., 0., 1.5, 2., 1.5, 0., -2., -4.],
    ),
];
/// The maximum length of a preset name.
const LONGEST_NAME: usize = 12;
/// Duration of the animation from one curve to another.
const TURNS: Duration = Duration::from_millis(420);
/// The step for the gain of a band, in dB. Page Up and Page Down use [`LEAP`].
const STEP: f32 = 0.5;
const LEAP: f32 = 3.;
/// Diameter of the area around a point that can be grabbed, and of the point
/// itself.
const REACH: f32 = 28.;
const POINT: f32 = 13.;
/// The space to the left of the curve contains the scale.
const LEFT: f32 = 44.;
const RIGHT: f32 = 16.;
const ABOVE: f32 = 14.;

/// The index of the active preset. The user's presets follow the built-in ones.
fn preset(equalizer: &Equalizer) -> Option<usize> {
    let own = equalizer.presets.iter().map(|preset| preset.gains.0);
    let mut all = PRESETS.iter().map(|preset| preset.1).chain(own);
    all.position(|gains| gains == equalizer.gains.0)
}

fn preset_name(index: usize, equalizer: &Equalizer) -> SharedString {
    match index.checked_sub(PRESETS.len()) {
        None => PRESETS[index].0().into(),
        Some(own) => equalizer.presets[own].name.clone().into(),
    }
}

/// The name of the active preset, or a label if it is off or customized.
pub fn name(equalizer: &Equalizer) -> SharedString {
    if !equalizer.enabled {
        return text::off().into();
    }
    match preset(equalizer) {
        Some(index) => preset_name(index, equalizer),
        None => text::own().into(),
    }
}

/// `2.5`, `3`.
fn decibels(gain: f32) -> String {
    let text = format!("{:.1}", gain.abs());
    text.trim_end_matches(".0").to_owned()
}

/// `+2.5`, `−3`, `0`.
fn signed(gain: f32) -> String {
    let sign = match gain {
        _ if gain > 0. => "+",
        _ if gain < 0. => "−",
        _ => "",
    };
    format!("{sign}{}", decibels(gain))
}

/// The curve of the current device.
struct Curve;

impl Setting for Curve {
    fn differs(&self, one: &Settings, other: &Settings) -> bool {
        let (one, other) = (&one.equalizer, &other.equalizer);
        one.enabled != other.enabled || one.gains != other.gains
    }

    fn copy(&self, from: &Settings, to: &mut Settings) {
        to.equalizer.enabled = from.equalizer.enabled;
        to.equalizer.gains = from.equalizer.gains;
    }

    fn undo(&self, before: &Settings, to: &mut Settings) {
        to.undo_equalizers(before);
    }
}

/// The band that is being dragged.
struct Held {
    band: usize,
    /// The settings at the start of the drag.
    before: Arc<Settings>,
    /// Vertical distance from the pointer to the point. It stays the same during
    /// the drag.
    off: Pixels,
}

pub struct Content {
    shown: Blend<BANDS>,
    held: Option<Held>,
    /// The band whose point was hit by the last press, if any.
    pressed: Option<usize>,
    hovered: Option<usize>,
    points: [FocusHandle; BANDS],
    /// The bounds of the curve, covering the full range of gains.
    plot: Rc<Cell<Bounds<Pixels>>>,
    name: Entity<InputState>,
    is_naming: bool,
}

impl Content {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = services(cx).settings.clone();
        cx.observe(&settings, |this, settings, cx| {
            let gains = settings.read(cx).equalizer.gains.0;
            if this.held.is_some() {
                this.shown.jump(gains);
            } else {
                this.shown.go(gains, cx);
            }
            cx.notify();
        })
        .detach();
        Self {
            shown: Blend::new(parts::now(cx).equalizer.gains.0, TURNS),
            held: None,
            pressed: None,
            hovered: None,
            points: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            plot: Rc::default(),
            name: cx.new(|cx| InputState::new(window, cx).placeholder(common::name())),
            is_naming: false,
        }
    }

    /// Also turns the equalizer on, so that the change is audible. Does nothing if
    /// the output device has changed during a drag, because the new one has an
    /// equalizer of its own.
    fn turn(&mut self, band: usize, gain: f32, cx: &mut Context<Self>) {
        let gain = (gain / STEP).round() * STEP;
        let held = self.held.as_ref();
        change(cx, |settings| {
            if held.is_none_or(|held| settings.has_sound_of(&held.before)) {
                settings.equalizer.gains.0[band] = gain.clamp(-MAX_BAND_GAIN, MAX_BAND_GAIN);
                settings.equalizer.enabled = true;
            }
        });
        cx.notify();
    }

    fn place(&self, band: usize, gain: f32) -> Point<Pixels> {
        let plot = self.plot.get();
        let size = plot.size;
        plot.origin
            + point(
                size.width * eq_plot::across(band),
                size.height * eq_plot::down(gain),
            )
    }

    /// The band and the gain at a position.
    fn at(&self, position: Point<Pixels>) -> (usize, f32) {
        let plot = self.plot.get();
        let from = position - plot.origin;
        eq_plot::at(from.x / plot.size.width, from.y / plot.size.height)
    }

    fn press(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (band, _) = self.at(event.position);
        let gain = parts::now(cx).equalizer.gains.0[band];
        let from = self.place(band, gain) - event.position;
        let is_on_point = from.x.as_f32().hypot(from.y.as_f32()) <= REACH / 2.;
        let was_pressed = std::mem::replace(&mut self.pressed, is_on_point.then_some(band));
        self.points[band].focus(window, cx);
        // Keeps surrounding elements from taking the focus away again.
        window.prevent_default();
        cx.stop_propagation();
        if is_on_point && event.click_count == 2 && was_pressed == Some(band) {
            return self.turn(band, 0., cx);
        }
        let off = if is_on_point { from.y } else { px(0.) };
        self.held = Some(Held {
            band,
            before: parts::now(cx),
            off,
        });
        self.pull(event.position, window, cx);
    }

    fn pull(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Held { band, off, .. }) = self.held else {
            return;
        };
        let (_, gain) = self.at(position + point(px(0.), off));
        self.turn(band, gain, cx);
        let now = parts::now(cx);
        if (self.held.as_ref()).is_some_and(|held| !now.has_sound_of(&held.before)) {
            return hide_tip(window, cx);
        }
        let gain = now.equalizer.gains.0[band];
        let at = self.place(band, gain) - point(px(0.), px(REACH / 2.));
        let text = format!("{} Hz　{} dB", NAMES[band], signed(gain));
        point_tip(&"equalizer-tip".into(), at, text.into(), window, cx);
    }

    fn let_go(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.held.take().is_some() {
            hide_tip(window, cx);
            cx.notify();
        }
    }

    fn key(
        &mut self,
        band: usize,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let gain = parts::now(cx).equalizer.gains.0[band];
        match event.keystroke.key.as_str() {
            "up" => self.turn(band, gain + STEP, cx),
            "down" => self.turn(band, gain - STEP, cx),
            "pageup" => self.turn(band, gain + LEAP, cx),
            "pagedown" => self.turn(band, gain - LEAP, cx),
            "home" | "delete" => self.turn(band, 0., cx),
            "left" => self.points[band.saturating_sub(1)].focus(window, cx),
            "right" => self.points[(band + 1).min(BANDS - 1)].focus(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// Opens the dialog that asks for the name of a new preset.
    fn ask_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.name
            .update(cx, |name, cx| name.set_value("", window, cx));
        self.is_naming = true;
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value();
        let name = name.trim();
        if name.is_empty() {
            return self.name.focus_handle(cx).focus(window, cx);
        }
        change(cx, |settings| {
            let equalizer = &mut settings.equalizer;
            equalizer.presets.push(Preset {
                name: name.into(),
                gains: equalizer.gains,
            });
        });
        self.is_naming = false;
        cx.notify();
    }

    fn naming(&self, cx: &mut Context<Self>) -> Dialog {
        let this = cx.weak_entity();
        let close = move |_: &mut Window, cx: &mut App| {
            let _ = this.update(cx, |this, cx| {
                this.is_naming = false;
                cx.notify();
            });
        };
        Dialog::new("equalizer-naming", self.is_naming)
            .title(text::presets_save())
            .width(px(360.))
            .begin_with(&self.name, cx)
            .child(TextField::new("preset-name", &self.name).max(LONGEST_NAME))
            .button(Button::new("cancel", common::cancel()).on_click({
                let close = close.clone();
                move |_, window, cx| close(window, cx)
            }))
            .button(
                Button::new("save", text::presets_keep())
                    .variant(ButtonVariant::Primary)
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            )
            .on_close(close)
    }

    /// Tracks the pointer during a drag, even outside of the plot or after the
    /// settings have been closed.
    fn following(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (this, is_held) = (cx.weak_entity(), self.held.is_some());
        canvas(
            |_, _, _| {},
            move |_, (), window, _| {
                if is_held {
                    window.set_window_cursor_style(CursorStyle::ClosedHand);
                }
                let moving = this.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        let _ = moving.update(cx, |this, cx| this.pull(event.position, window, cx));
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                        let _ = this.update(cx, |this, cx| this.let_go(window, cx));
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }
}

/// Deletes one of the user's presets and offers to undo it.
fn delete(own: usize, cx: &mut App) {
    let Some(preset) = parts::now(cx).equalizer.presets.get(own).cloned() else {
        return;
    };
    change(cx, |settings| {
        settings.equalizer.presets.remove(own);
    });
    let deleted = Toast::new(text::presets_deleted(&preset.name));
    toast(
        cx,
        deleted.action(common::undo(), move |_, cx| {
            change(cx, |settings| {
                let presets = &mut settings.equalizer.presets;
                presets.insert(own.min(presets.len()), preset.clone());
            });
        }),
    );
}

/// The curve with its header and labels, and the state to draw it once.
struct Board {
    this: WeakEntity<Content>,
    equalizer: Equalizer,
    preset: Option<usize>,
    shown: Blend<BANDS>,
    held: Option<usize>,
    hovered: Option<usize>,
    points: [FocusHandle; BANDS],
    plot: Rc<Cell<Bounds<Pixels>>>,
}

impl Board {
    fn head(&self, cx: &App) -> Div {
        let theme = cx.theme();
        let is_on = self.equalizer.enabled;
        let title = if is_on {
            name(&self.equalizer)
        } else {
            text::turned_off().into()
        };
        let act = match self.preset {
            None => {
                let this = self.this.clone();
                Some(button(
                    "preset-save",
                    text::presets_save(),
                    move |window, cx| {
                        let _ = this.update(cx, |this, cx| this.ask_name(window, cx));
                    },
                ))
            }
            Some(index) => index.checked_sub(PRESETS.len()).map(|own| {
                button("preset-delete", text::presets_delete(), move |_, cx| {
                    delete(own, cx)
                })
            }),
        };
        div()
            .h(px(54.))
            .pl(px(16.))
            .pr(px(12.))
            .flex()
            .items_center()
            .gap(px(12.))
            .child(switch("equalizer", setting!(equalizer.enabled), cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .when(!is_on, |title| title.text_color(theme.text_tertiary))
                    .child(title),
            )
            .children(act.map(|act| act.variant(ButtonVariant::Ghost)))
    }

    /// The grid behind the curve, and the labels of its horizontal lines.
    fn grid(cx: &App) -> impl Iterator<Item = Div> + use<> {
        const EVERY: f32 = 6.;
        let theme = cx.theme();
        let (faint, zero) = (theme.ink(0.05), theme.ink(0.16));
        let (size, color) = (theme.text_of(10.), theme.text_tertiary);
        let level = (-2_i8..=2).flat_map(move |line| {
            let gain = f32::from(line) * EVERY;
            let top = relative(eq_plot::down(gain));
            let scale = div()
                .absolute()
                .top(top)
                .left(px(-LEFT))
                .w(px(LEFT - 8.))
                .mt(px(-8.))
                .line_height(px(16.))
                .text_right()
                .text_size(size)
                .text_color(color)
                .child(signed(gain));
            let line = div()
                .absolute()
                .top(top)
                .left_0()
                .right_0()
                .h(px(1.))
                .bg(if line == 0 { zero } else { faint });
            [line, scale]
        });
        let upright = (0..BANDS).map(move |band| {
            div()
                .absolute()
                .left(relative(eq_plot::across(band)))
                .top_0()
                .bottom_0()
                .w(px(1.))
                .bg(faint)
        });
        level.chain(upright)
    }

    /// The point of a band. It takes the keyboard focus for the band.
    fn point(&self, band: usize, gain: f32, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let half = window.box_length(px(REACH)) / 2.;
        let is_on = self.equalizer.enabled;
        let is_held = self.held == Some(band);
        let handle = &self.points[band];
        let is_steered = handle.is_focused(window) && window.last_input_was_keyboard();
        let is_near = is_on && self.held.is_none() && self.hovered == Some(band);
        let (halo, grown) = if is_held {
            (9., 1.15)
        } else if is_near || is_steered {
            (8., 1.)
        } else {
            (0., 1.)
        };
        let id = |part| ElementId::from((part, band));
        let halo = transition(id("equalizer-halo"), halo, motion::fade(), window, cx);
        let grown = spring(id("equalizer-point"), grown, motion::quick(), window, cx);
        let theme = cx.theme();
        let (surface, edge, wide) = if is_on {
            (theme.thumb, theme.accent, 2.5)
        } else {
            (theme.raised, theme.text_tertiary, 2.)
        };
        let round = |across: f32| {
            div()
                .absolute()
                .inset(px((REACH - across * grown) / 2.))
                .rounded_full()
        };
        let value = self.equalizer.gains.0[band];
        let (keys, hovers) = (self.this.clone(), self.this.clone());
        div()
            .id(("equalizer-band", band))
            .absolute()
            .left(relative(eq_plot::across(band)))
            .top(relative(eq_plot::down(gain)))
            .ml(-half)
            .mt(-half)
            .size(px(REACH))
            .rounded_full()
            .cursor(CursorStyle::OpenHand)
            .track_focus(handle)
            .key_context(focus::STEERED)
            .role(Role::Slider)
            .aria_label(format!("{} Hz", NAMES[band]))
            .aria_numeric_value(value.into())
            .aria_min_numeric_value((-MAX_BAND_GAIN).into())
            .aria_max_numeric_value(MAX_BAND_GAIN.into())
            .aria_value(format!("{} dB", signed(value)))
            .on_key_down(move |event, window, cx| {
                let _ = keys.update(cx, |this, cx| this.key(band, event, window, cx));
            })
            .on_hover(move |is_over, _, cx| {
                let _ = hovers.update(cx, |this, cx| {
                    if *is_over {
                        this.hovered = Some(band);
                    } else if this.hovered == Some(band) {
                        this.hovered = None;
                    }
                    cx.notify();
                });
            })
            .when(halo > 0., |point| {
                point.child(round(POINT + 2. * halo).bg(theme.accent_soft))
            })
            .child(round(POINT).shadow(theme.shadow_thumb()))
            .child(round(POINT + 2. * wide).bg(edge))
            .child(round(POINT).bg(surface))
    }

    fn plot(&self, window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
        let is_on = self.equalizer.enabled;
        let gains = self.shown.sample(window, cx);
        let theme = cx.theme();
        let accent = theme.accent;
        let line = if is_on { accent } else { theme.text_tertiary };
        let line = transition("equalizer-line", line, motion::fade(), window, cx);
        let fill = if is_on { 1. } else { 0. };
        let fill = transition("equalizer-fill", fill, motion::fade(), window, cx);
        let points: Vec<_> = (0..BANDS)
            .map(|band| self.point(band, gains[band], window, cx).into_any_element())
            .collect();
        let (plot, this) = (self.plot.clone(), self.this.clone());
        div()
            .id("equalizer-plot")
            .relative()
            .h(eq_plot::height(window.viewport_size().height))
            .cursor(CursorStyle::ResizeUpDown)
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                let _ = this.update(cx, |this, cx| this.press(event, window, cx));
            })
            .child(
                div()
                    .absolute()
                    .left(px(LEFT))
                    .right(px(RIGHT))
                    .top(px(ABOVE))
                    .bottom(px(ABOVE))
                    .child(
                        canvas(move |bounds, _, _| plot.set(bounds), |_, _, _, _| {})
                            .absolute()
                            .size_full(),
                    )
                    .children(Self::grid(cx))
                    .child(eq_plot::curve(gains, line, accent.opacity(fill)))
                    .children(points),
            )
    }

    fn feet(&self, cx: &App) -> Div {
        let theme = cx.theme();
        let is_on = self.equalizer.enabled;
        let feet = NAMES
            .iter()
            .zip(self.equalizer.gains.0)
            .map(|(name, gain)| {
                let color = if is_on && gain != 0. {
                    theme.text
                } else {
                    theme.text_tertiary
                };
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(1.))
                    .child(
                        div()
                            .text_size(theme.text_small)
                            .font_weight(FontWeight::MEDIUM)
                            .font_features(format::tabular())
                            .text_color(color)
                            .child(signed(gain)),
                    )
                    .child(*name)
            });
        div()
            .pt(px(4.))
            .pl(px(LEFT))
            .pr(px(RIGHT))
            .pb(px(14.))
            .flex()
            .line_height(relative(1.4))
            .text_size(theme.text_caption)
            .text_color(theme.text_tertiary)
            .children(feet)
    }

    fn draw(self, window: &mut Window, cx: &mut App) -> Div {
        div()
            .child(self.head(cx))
            .child(self.plot(window, cx))
            .child(self.feet(cx))
    }
}

fn presets(equalizer: &Equalizer, chosen: Option<usize>) -> Div {
    let gains = PRESETS
        .iter()
        .map(|preset| Gains(preset.1))
        .chain(equalizer.presets.iter().map(|preset| preset.gains));
    let chips = gains.enumerate().map(|(index, gains)| {
        Chip::new(("preset", index), preset_name(index, equalizer))
            .chosen(equalizer.enabled && chosen == Some(index))
            .on_click(move |_, _, cx| {
                change(cx, |settings| {
                    settings.equalizer.gains = gains;
                    settings.equalizer.enabled = true;
                });
            })
    });
    div().flex().flex_wrap().gap(px(8.)).children(chips)
}

impl Shows for Content {
    fn groups(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let equalizer = parts::now(cx).equalizer.clone();
        let chosen = preset(&equalizer);

        let highest = equalizer.gains.0.iter().copied().fold(0., f32::max);
        let is_on = equalizer.enabled;
        let guards = equalizer.prevent_clipping;
        let guard = Item::switch(
            "prevent-clipping",
            text::clipping(),
            setting!(equalizer.prevent_clipping),
        )
        .hint(if guards && is_on && highest > 0. {
            text::clipping_hint_now(decibels(highest))
        } else {
            text::clipping_hint().to_owned()
        })
        .words(text::clipping_words())
        .dim(!is_on);

        let board = Board {
            this: cx.weak_entity(),
            equalizer: equalizer.clone(),
            preset: chosen,
            shown: self.shown,
            held: self.held.as_ref().map(|held| held.band),
            hovered: self.hovered,
            points: self.points.clone(),
            plot: self.plot.clone(),
        };
        let curve = Item::block("equalizer", text::curve(), move |window, cx| {
            board.draw(window, cx)
        })
        .flush()
        .words(text::curve_words())
        .of(Curve);
        let presets = Item::block("equalizer-presets", text::presets(), move |_, _| {
            presets(&equalizer, chosen)
        })
        .words(text::presets_words());

        vec![
            Group::new().item(curve).item(presets),
            Group::new().item(guard),
        ]
    }

    fn entered(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.shown.jump(parts::now(cx).equalizer.gains.0);
    }

    fn over(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let over = div().child(self.following(cx)).child(self.naming(cx));
        Some(over.into_any_element())
    }
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use gpui::{Modifiers, TestAppContext, size};

    use super::*;
    use crate::made_up;

    struct Page(Entity<Content>);

    impl gpui::Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    #[gpui::test]
    fn a_drag_ends_when_the_output_device_changes(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        made_up::until(cx, "the output device", |cx| {
            let settings = services(cx).engine.preferences().get();
            settings.remembered.output.is_some()
        });
        let (page, cx) =
            cx.add_window_view(|window, cx| Page(cx.new(|cx| Content::new(window, cx))));
        let content = cx.read(|cx| page.read(cx).0.clone());
        let equalizer = |cx: &App| parts::now(cx).equalizer.clone();
        let at = |down: f32| point(px(40.), px(down));
        let press = |down, cx: &mut gpui::VisualTestContext| {
            content.update_in(cx, |content, window, cx| {
                let event = MouseDownEvent {
                    button: MouseButton::Left,
                    position: at(down),
                    modifiers: Modifiers::none(),
                    click_count: 1,
                    first_mouse: false,
                };
                content.press(&event, window, cx);
            });
        };
        cx.update(|_, cx| {
            let plot = Bounds::new(point(px(0.), px(0.)), size(px(800.), px(240.)));
            content.read(cx).plot.set(plot);
        });

        press(60., cx);
        let speakers = cx.read(equalizer);
        assert!(speakers.enabled && speakers.gains != Gains::default());
        cx.update(|_, cx| {
            change(cx, |settings| {
                settings.use_output(&"headphones".into());
                settings.equalizer.enabled = false;
                settings.equalizer.gains = Gains::default();
            });
        });
        content.update_in(cx, |content, window, cx| content.pull(at(20.), window, cx));
        let headphones = cx.read(equalizer);
        assert!(!headphones.enabled && headphones.gains == Gains::default());

        // The next drag works again.
        content.update_in(cx, |content, window, cx| content.let_go(window, cx));
        press(20., cx);
        assert!(cx.read(equalizer).enabled);
        let current = cx.read(|cx| parts::now(cx).remembered.devices[0].gains);
        assert_eq!(current, speakers.gains);
    }
}
