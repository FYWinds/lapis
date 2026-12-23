//! Finds a colour: a bar with all hues, an area with the shades of one, and a
//! field to type it into.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    Bounds, Context, CursorStyle, DispatchPhase, Div, Entity, EventEmitter, FocusHandle, Hsla,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Render,
    Role, Task, Window, black, canvas, div, linear_color_stop, linear_gradient, prelude::*, px,
    relative, rgb, white,
};
use gpui_base::input::InputEvent;
use lapis_store::settings::Color;
use lapis_ui::{ActiveTheme, InputState, TextField, focus, focus_ring};

use crate::text::settings_look as text;

/// After this long without a change it is the one that was looked for.
const SETTLES: Duration = Duration::from_millis(500);
const AREA: f32 = 148.;
const BAR: f32 = 14.;
const THUMB: f32 = 16.;

/// A colour by what one looks for. Unlike the colour alone it still has a hue
/// where that cannot be seen, in black or grey.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Shade {
    /// All parts go from 0 to 1. The hue is red at both ends.
    hue: f32,
    saturation: f32,
    value: f32,
}

impl Shade {
    fn color(self) -> Color {
        let turn = self.hue * 6.;
        let part = |from: f32| {
            let along = (turn + from) % 6.;
            let rise = along.min(4. - along).clamp(0., 1.);
            let part = self.value * (1. - self.saturation * rise);
            (part * 255.).round() as u32
        };
        Color(part(5.) << 16 | part(3.) << 8 | part(1.))
    }

    /// The same colour as `color`, and what it does not say as it was.
    fn at(self, color: Color) -> Self {
        let [_, r, g, b] = color.0.to_be_bytes().map(|part| f32::from(part) / 255.);
        let value = r.max(g).max(b);
        let chroma = value - r.min(g).min(b);
        if value == 0. {
            return Self { value, ..self };
        }
        let saturation = chroma / value;
        if chroma == 0. {
            return Self {
                saturation,
                value,
                ..self
            };
        }
        let turn = if value == r {
            ((g - b) / chroma).rem_euclid(6.)
        } else if value == g {
            (b - r) / chroma + 2.
        } else {
            (r - g) / chroma + 4.
        };
        Self {
            hue: turn / 6.,
            saturation,
            value,
        }
    }

    /// The hue at its fullest.
    fn pure(self) -> Hsla {
        let pure = Self {
            saturation: 1.,
            value: 1.,
            ..self
        };
        rgb(pure.color().0).into()
    }
}

/// What the pointer can take hold of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Area,
    Bar,
}

pub enum ColorEvent {
    /// The user is still looking.
    Tried(Color),
    /// They have let go, or go no further.
    Chosen(Color),
}

pub struct ColorPicker {
    shade: Shade,
    /// The last one that was told, or came from outside.
    chosen: Color,
    field: Entity<InputState>,
    /// What is in the field is no colour, and will not become one.
    is_bad: bool,
    held: Option<Part>,
    area: Handle,
    bar: Handle,
    settling: Task<()>,
}

/// Where a part is, and its focus.
struct Handle {
    focus: FocusHandle,
    place: Rc<Cell<Bounds<Pixels>>>,
}

impl EventEmitter<ColorEvent> for ColorPicker {}

/// The `#` need not be typed.
fn typed(text: &str) -> Option<Color> {
    format!("#{}", digits(text)).parse().ok()
}

fn digits(text: &str) -> &str {
    let text = text.trim();
    text.strip_prefix('#').unwrap_or(text)
}

impl ColorPicker {
    pub fn new(color: Color, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("#RRGGBB")
                .default_value(color.to_string())
        });
        cx.subscribe_in(
            &field,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => this.typed(cx),
                InputEvent::PressEnter { .. } | InputEvent::Blur => this.left(window, cx),
                InputEvent::Focus => {}
            },
        )
        .detach();
        let handle = |cx: &mut Context<Self>| Handle {
            focus: cx.focus_handle().tab_stop(true),
            place: Rc::default(),
        };
        let red = Shade {
            hue: 0.,
            saturation: 1.,
            value: 1.,
        };
        Self {
            shade: red.at(color),
            chosen: color,
            field,
            is_bad: false,
            held: None,
            area: handle(cx),
            bar: handle(cx),
            settling: Task::ready(()),
        }
    }

    /// Goes to a colour that was chosen somewhere else.
    pub fn show(&mut self, color: Color, window: &mut Window, cx: &mut Context<Self>) {
        if color == self.chosen {
            return;
        }
        self.chosen = color;
        self.settling = Task::ready(());
        self.shade = self.shade.at(color);
        self.write(window, cx);
    }

    fn write(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.is_bad = false;
        let text = self.shade.color().to_string();
        self.field
            .update(cx, |field, cx| field.set_value(text, window, cx));
        cx.notify();
    }

    fn try_out(&mut self, shade: Shade, cx: &mut Context<Self>) {
        self.shade = shade;
        cx.emit(ColorEvent::Tried(shade.color()));
        self.settling = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLES).await;
            let _ = this.update(cx, |this, cx| this.settle(cx));
        });
        cx.notify();
    }

    fn settle(&mut self, cx: &mut Context<Self>) {
        self.settling = Task::ready(());
        let color = self.shade.color();
        if color != self.chosen {
            self.chosen = color;
            cx.emit(ColorEvent::Chosen(color));
        }
    }

    fn typed(&mut self, cx: &mut Context<Self>) {
        let text = self.field.read(cx).value();
        match typed(&text) {
            Some(color) => {
                self.is_bad = false;
                self.try_out(self.shade.at(color), cx);
            }
            None => {
                let digits = digits(&text);
                let may_become_one =
                    digits.len() < 6 && digits.bytes().all(|it| it.is_ascii_hexdigit());
                self.is_bad = !may_become_one;
                cx.notify();
            }
        }
    }

    /// Nothing more will be typed.
    fn left(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The pointer has taken over, and says itself when it is done.
        if self.held.is_some() {
            return;
        }
        if typed(&self.field.read(cx).value()).is_some() {
            self.write(window, cx);
            self.settle(cx);
        } else {
            self.is_bad = true;
            cx.notify();
        }
    }

    fn handle(&self, part: Part) -> &Handle {
        match part {
            Part::Area => &self.area,
            Part::Bar => &self.bar,
        }
    }

    fn press(
        &mut self,
        part: Part,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.handle(part).focus.focus(window, cx);
        // Nothing around it takes the focus away again.
        window.prevent_default();
        cx.stop_propagation();
        self.held = Some(part);
        self.pull(event.position, window, cx);
    }

    fn pull(&mut self, to: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(part) = self.held else {
            return;
        };
        let place = self.handle(part).place.get();
        let from = to - place.origin;
        let across = (from.x / place.size.width).clamp(0., 1.);
        let down = (from.y / place.size.height).clamp(0., 1.);
        self.go(
            match part {
                Part::Area => Shade {
                    saturation: across,
                    value: 1. - down,
                    ..self.shade
                },
                Part::Bar => Shade {
                    hue: across,
                    ..self.shade
                },
            },
            window,
            cx,
        );
    }

    fn go(&mut self, shade: Shade, window: &mut Window, cx: &mut Context<Self>) {
        if shade != self.shade {
            self.try_out(shade, cx);
            self.write(window, cx);
        }
    }

    fn let_go(&mut self, cx: &mut Context<Self>) {
        if self.held.take().is_some() {
            self.settle(cx);
            cx.notify();
        }
    }

    fn key(
        &mut self,
        part: Part,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let modifiers = event.keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform {
            return;
        }
        let step = if modifiers.shift { 0.1 } else { 0.01 };
        let (across, up) = match event.keystroke.key.as_str() {
            "left" => (-step, 0.),
            "right" => (step, 0.),
            "up" => (0., step),
            "down" => (0., -step),
            _ => return,
        };
        cx.stop_propagation();
        let mut shade = self.shade;
        match part {
            Part::Area => {
                shade.saturation = (shade.saturation + across).clamp(0., 1.);
                shade.value = (shade.value + up).clamp(0., 1.);
            }
            Part::Bar => shade.hue = (shade.hue + across + up).clamp(0., 1.),
        }
        self.go(shade, window, cx);
    }

    /// Follows the pointer once it has hold of something, wherever it goes.
    fn following(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (this, is_held) = (cx.weak_entity(), self.held.is_some());
        canvas(
            |_, _, _| {},
            move |_, (), window, _| {
                if !is_held {
                    return;
                }
                let moving = this.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        let _ = moving.update(cx, |this, cx| {
                            // Without the button it was let go outside of the
                            // window.
                            if event.pressed_button == Some(MouseButton::Left) {
                                this.pull(event.position, window, cx);
                            } else {
                                this.let_go(cx);
                            }
                        });
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                        let _ = this.update(cx, |this, cx| this.let_go(cx));
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    /// What both parts have in common.
    fn part(
        &self,
        part: Part,
        thumb: (f32, f32, Hsla),
        radius: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (gpui::Stateful<Div>, Div) {
        let handle = self.handle(part);
        let ring = focus_ring(&handle.focus, radius, window, cx);
        let (id, label, value) = match part {
            Part::Area => {
                let Shade {
                    saturation, value, ..
                } = self.shade;
                let said = format!("{:.0}%, {:.0}%", saturation * 100., value * 100.);
                ("color-area", text::icon_color_shade(), said)
            }
            Part::Bar => {
                let said = format!("{:.0}°", self.shade.hue * 360.);
                ("color-bar", text::icon_color_hue(), said)
            }
        };
        let theme = cx.theme();
        let (across, down, color) = thumb;
        let thumb = div()
            .absolute()
            .left(relative(across))
            .top(relative(down))
            .m(px(-THUMB / 2.))
            .size(px(THUMB))
            .rounded_full()
            .border(px(2.5))
            .border_color(white())
            .bg(color)
            .shadow(theme.shadow_thumb());
        let place = handle.place.clone();
        let over = div()
            .absolute()
            .inset_0()
            .child(
                canvas(move |bounds, _, _| place.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(thumb)
            .children(ring);
        let control = div()
            .id(id)
            .relative()
            .rounded(radius)
            .cursor(CursorStyle::PointingHand)
            .track_focus(&handle.focus)
            .key_context(focus::STEERED)
            .role(Role::Slider)
            .aria_label(label)
            .aria_value(value)
            .on_key_down(cx.listener(move |this, event, window, cx| {
                this.key(part, event, window, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event, window, cx| this.press(part, event, window, cx)),
            );
        (control, over)
    }
}

/// From the left to the right, or from the top to the bottom.
fn fading(angle: f32, from: Hsla, to: Hsla) -> gpui::Background {
    linear_gradient(
        angle,
        linear_color_stop(from, 0.),
        linear_color_stop(to, 1.),
    )
}

impl Render for ColorPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shade = self.shade;
        let pure = shade.pure();
        let color = rgb(shade.color().0).into();
        let radius = cx.theme().radius_md;
        let thumb = (shade.saturation, 1. - shade.value, color);
        let (area, over) = self.part(Part::Area, thumb, radius, window, cx);
        let layer = || div().absolute().inset_0().rounded(radius);
        let area = area
            .h(px(AREA))
            .bg(pure)
            .child(layer().bg(fading(90., white(), white().opacity(0.))))
            .child(layer().bg(fading(180., black().opacity(0.), black())))
            .child(over);

        const HUES: usize = 6;
        let round = px(BAR / 2.);
        let (bar, over) = self.part(Part::Bar, (shade.hue, 0.5, pure), round, window, cx);
        let hue = |at: usize| Shade {
            hue: at as f32 / HUES as f32,
            ..shade
        };
        let hues = (0..HUES).map(|at| {
            div()
                .flex_1()
                .when(at == 0, |part| part.rounded_l(round))
                .when(at == HUES - 1, |part| part.rounded_r(round))
                .bg(fading(90., hue(at).pure(), hue(at + 1).pure()))
        });
        let bar = bar.h(px(BAR)).flex().children(hues).child(over);

        let bad = self.is_bad.then(text::icon_color_bad);
        div()
            .flex()
            .gap(px(20.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .child(area)
                    .child(bar),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(176.))
                    .child(TextField::new("color-text", &self.field).error(bad)),
            )
            .child(self.following(cx))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::{Modifiers, TestAppContext, point};

    use super::*;

    #[test]
    fn a_colour_stays_the_same_by_its_shade() {
        let grey = Shade {
            hue: 0.4,
            saturation: 0.,
            value: 0.5,
        };
        for part in (0..=0xff).step_by(15) {
            for other in (0..=0xff).step_by(17) {
                for color in [
                    part << 16 | other << 8 | 0x37,
                    part << 8 | other,
                    other << 16 | part,
                ] {
                    assert_eq!(grey.at(Color(color)).color(), Color(color), "{color:06x}");
                }
            }
        }
        // It comes back to its hue from where there is none.
        let green = Shade {
            hue: 1. / 3.,
            saturation: 0.6,
            value: 0.5,
        };
        assert_eq!(green.at(Color(0)).hue, green.hue);
        assert_eq!(green.at(Color(0)).saturation, green.saturation);
        assert_eq!(green.at(Color(0xffffff)).hue, green.hue);
        let red_again = Shade { hue: 1., ..green };
        assert_eq!(red_again.color(), Shade { hue: 0., ..green }.color());
    }

    #[gpui::test]
    fn only_what_is_let_go_or_typed_to_the_end_is_chosen(cx: &mut TestAppContext) {
        const FIRST: Color = Color(0x2040ff);
        cx.update(|cx| lapis_ui::init(cx, lapis_ui::Looks::default()));
        let (picker, cx) = cx.add_window_view(|window, cx| ColorPicker::new(FIRST, window, cx));
        let told = Rc::<RefCell<(usize, Vec<Color>)>>::default();
        let telling = told.clone();
        cx.update(|_, cx| {
            cx.subscribe(&picker, move |_, event, _| {
                let mut told = telling.borrow_mut();
                match event {
                    ColorEvent::Tried(_) => told.0 += 1,
                    ColorEvent::Chosen(color) => told.1.push(*color),
                }
            })
            .detach();
        });
        cx.run_until_parked();

        let area = picker.read_with(cx, |it, _| it.area.place.get());
        let at = |x: f32, y: f32| area.origin + point(area.size.width * x, area.size.height * y);
        let (left, none) = (MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_down(at(0.5, 0.5), left, none);
        cx.run_until_parked();
        cx.simulate_mouse_move(at(0.7, 0.2), left, none);
        // Beyond the corner is at the corner.
        cx.simulate_mouse_move(at(-0.1, -0.1), left, none);
        assert!(told.borrow().0 >= 3 && told.borrow().1.is_empty());
        cx.simulate_mouse_up(at(-0.1, -0.1), left, none);
        assert_eq!(told.borrow().1, [Color(0xffffff)]);

        let field = picker.read_with(cx, |it, _| it.field.clone());
        let mut write = |text: &str| {
            cx.update(|window, cx| {
                field.update(cx, |field, cx| {
                    field.focus(window, cx);
                    field.select_all(window, cx);
                    field.replace(text.to_owned(), window, cx);
                });
            });
            cx.run_until_parked();
            cx.executor().advance_clock(SETTLES);
            cx.run_until_parked();
            picker.read_with(cx, |it, _| it.is_bad)
        };
        for (text, is_bad) in [("#12", false), ("12345g", true), ("#1234567", true)] {
            assert_eq!(write(text), is_bad, "{text}");
        }
        assert_eq!(told.borrow().1.len(), 1);
        assert!(!write("a1B2c3"));
        assert_eq!(told.borrow().1, [Color(0xffffff), Color(0xa1b2c3)]);
    }

    #[gpui::test]
    fn the_arrows_move_it(cx: &mut TestAppContext) {
        cx.update(|cx| lapis_ui::init(cx, lapis_ui::Looks::default()));
        let (picker, cx) =
            cx.add_window_view(|window, cx| ColorPicker::new(Color(0x808080), window, cx));
        cx.update(|window, cx| {
            let focus = picker.read(cx).area.focus.clone();
            focus.focus(window, cx);
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("shift-up down shift-right");
        let shade = picker.read_with(cx, |it, _| it.shade);
        assert!((shade.saturation - 0.1).abs() < 1e-4, "{shade:?}");
        assert!(
            (shade.value - (128. / 255. + 0.09)).abs() < 1e-4,
            "{shade:?}"
        );
    }
}
