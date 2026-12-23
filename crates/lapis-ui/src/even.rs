//! Looks at what is drawn: whether one thing lies in the middle of the other.

use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Context, HeadlessAppContext, IntoElement,
    Render, Window, div, prelude::*, px, rgb, size,
};
use gpui_base::slider::SliderState;

use crate::{ActiveTheme, Assets, BarButton, Checkbox, IconName, PlayButton, Slider, Toggle};

const FACTORS: [f32; 7] = [1., 1.25, 1.5, 1.75, 1.875, 2., 2.25];
const BLACK: [u8; 3] = [0; 3];
const GREY: [u8; 3] = [0x60; 3];
const WHITE: [u8; 3] = [255; 3];
const ACCENT: [u8; 3] = [0xf0, 0x55, 0x6a];

type Draw = Box<dyn Fn(&mut Window, &mut App) -> AnyElement>;

struct Specimen {
    ground: [u8; 3],
    draw: Draw,
}

impl Render for Specimen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .size_full()
            .p(px(16.))
            .flex()
            .items_start()
            .font(theme.font())
            .text_size(theme.text_body)
            .text_color(theme.text)
            .bg(color(self.ground))
            .child((self.draw)(window, cx))
    }
}

/// The distances at the left, right, top and bottom, in pixels.
type Sides = [usize; 4];

struct Picture {
    width: usize,
    pixels: Vec<[u8; 3]>,
}

/// From the first to the last, both included.
#[derive(Debug, Clone, Copy)]
struct Area {
    x: (usize, usize),
    y: (usize, usize),
}

impl Picture {
    fn area(&self, within: Option<Area>, is_part: impl Fn([u8; 3]) -> bool) -> Area {
        let mut area = Area {
            x: (usize::MAX, 0),
            y: (usize::MAX, 0),
        };
        for (at, pixel) in self.pixels.iter().enumerate() {
            let (x, y) = (at % self.width, at / self.width);
            let is_within = within.is_none_or(|area| {
                (area.x.0..=area.x.1).contains(&x) && (area.y.0..=area.y.1).contains(&y)
            });
            if is_within && is_part(*pixel) {
                area.x = (area.x.0.min(x), area.x.1.max(x));
                area.y = (area.y.0.min(y), area.y.1.max(y));
            }
        }
        area
    }

    /// The distances around what has the colour of `inner` more than that of
    /// what is around it. The outermost `rim` of that, of its height, is left out:
    /// a round edge mixes with the ground.
    fn sides(&self, colors: Colors, rim: f32) -> Sides {
        let far = |a: [u8; 3], b: [u8; 3]| -> u32 {
            let apart = |at: usize| u32::from(a[at].abs_diff(b[at]));
            (0..3).map(|at| apart(at).pow(2)).sum()
        };
        let Colors {
            ground,
            body,
            inner,
        } = colors;
        let least = far(ground, body) / 4;
        let outer = self.area(None, |pixel| far(pixel, ground) > least);
        let rim = ((outer.y.1 - outer.y.0) as f32 * rim) as usize;
        let within = Area {
            x: (outer.x.0 + rim, outer.x.1 - rim),
            y: (outer.y.0 + rim, outer.y.1 - rim),
        };
        let own = self.area(Some(within), |pixel| far(pixel, inner) < far(pixel, body));
        [
            own.x.0 - outer.x.0,
            outer.x.1 - own.x.1,
            own.y.0 - outer.y.0,
            outer.y.1 - own.y.1,
        ]
    }
}

#[derive(Clone, Copy)]
struct Colors {
    ground: [u8; 3],
    body: [u8; 3],
    inner: [u8; 3],
}

struct Stage {
    cx: HeadlessAppContext,
}

impl Stage {
    fn new() -> Self {
        let mut cx = HeadlessAppContext::with_platform(
            gpui_platform::current_text_system(),
            Arc::new(Assets),
            gpui_platform::current_headless_renderer,
        );
        cx.update(|cx| {
            crate::init(cx, crate::Looks::default());
            // The part of a switch or a slider that is off is red as well: there
            // is one colour around the thumb then.
            let theme = cx.global_mut::<crate::Theme>();
            theme.track = theme.accent;
        });
        Self { cx }
    }

    fn draw(&mut self, factor: f32, ground: [u8; 3], draw: Draw) -> Picture {
        let room = size(px(200.), px(80.));
        let window = self
            .cx
            .open_window(room, |_, cx| cx.new(|_| Specimen { ground, draw }))
            .unwrap();
        let window = AnyWindowHandle::from(window);
        self.cx
            .update_window(window, |_, window, _| {
                crate::center_exactly(window);
                window.set_scale_factor(factor);
            })
            .unwrap();
        // Until everything has come to rest.
        for _ in 0..3 {
            self.cx.run_until_parked();
            self.cx.advance_clock(Duration::from_secs(2));
            self.cx
                .update_window(window, |_, window, cx| {
                    window.refresh();
                    window.draw(cx).clear(cx);
                })
                .unwrap();
        }
        let image = self.cx.capture_screenshot(window).unwrap();
        // The picture is as large as at the scale of the display.
        let whole = image.size().width.0 as usize;
        let part = room.map(|length| (length.as_f32() * factor) as usize);
        let rows = image.as_bytes().as_chunks::<4>().0.chunks(whole);
        let pixels = rows
            .take(part.height)
            .flat_map(|row| &row[..part.width.min(whole)]);
        Picture {
            width: part.width.min(whole),
            pixels: pixels.map(|&[b, g, r, _]| [r, g, b]).collect(),
        }
    }
}

fn color([r, g, b]: [u8; 3]) -> gpui::Rgba {
    rgb(u32::from_be_bytes([0, r, g, b]))
}

/// White on a grey plate.
fn plate(what: impl IntoElement) -> AnyElement {
    div()
        .w(px(64.))
        .h(px(40.))
        .flex()
        .items_center()
        .justify_center()
        .bg(color(GREY))
        .text_color(gpui::white())
        .child(what)
        .into_any_element()
}

const ON_PLATE: Colors = Colors {
    ground: BLACK,
    body: GREY,
    inner: WHITE,
};
const ON_ACCENT: Colors = Colors {
    body: ACCENT,
    ..ON_PLATE
};

/// Fails where the two sides differ by more than this.
#[track_caller]
fn assert_even(name: &str, sides: Sides, most: usize, factor: f32) {
    let [left, right, top, bottom] = sides;
    let is_even = left.abs_diff(right) <= most && top.abs_diff(bottom) <= most;
    assert!(is_even, "{name} at {factor}: {sides:?}");
}

#[test]
fn a_switch_has_one_distance_all_around_its_thumb() {
    let mut stage = Stage::new();
    for factor in FACTORS {
        let mut rest = |checked: bool| {
            let draw = move |_: &mut Window, _: &mut App| {
                Toggle::new("toggle", checked).into_any_element()
            };
            stage
                .draw(factor, BLACK, Box::new(draw))
                .sides(ON_ACCENT, 0.)
        };
        let [_, right, top, bottom] = rest(true);
        assert_eq!([right, top], [bottom; 2], "on, at {factor}");
        let [left, _, top, bottom] = rest(false);
        assert_eq!([left, top], [bottom; 2], "off, at {factor}");
        assert_eq!(left, right, "both ends, at {factor}");
    }
}

#[test]
fn icons_are_in_the_middle_of_their_button() {
    let mut stage = Stage::new();
    for factor in FACTORS {
        for icon in [
            IconName::VolumeX,
            IconName::Volume1,
            IconName::Volume2,
            IconName::HeartFilled,
            IconName::ListEnd,
            IconName::Check,
            IconName::X,
            IconName::PauseFilled,
        ] {
            let draw = move |_: &mut Window, _: &mut App| {
                plate(BarButton::new("button", icon).color(gpui::white()))
            };
            let picture = stage.draw(factor, BLACK, Box::new(draw));
            let sides = picture.sides(ON_PLATE, 0.);
            assert_even(&format!("{icon:?}"), sides, 1, factor);
        }
        let draw = |_: &mut Window, _: &mut App| Checkbox::new("checkbox", true).into_any_element();
        let sides = stage.draw(factor, BLACK, Box::new(draw));
        assert_even("checkbox", sides.sides(ON_ACCENT, 0.15), 1, factor);
        let draw = |_: &mut Window, _: &mut App| {
            let button = PlayButton::new("play", 38., |_, _, _| {});
            button.playing(true).into_any_element()
        };
        let colors = Colors {
            ground: BLACK,
            body: WHITE,
            inner: [0x18, 0x18, 0x1c],
        };
        let sides = stage.draw(factor, BLACK, Box::new(draw)).sides(colors, 0.2);
        assert_even("play button", sides, 0, factor);
    }
}

#[test]
fn letters_are_in_the_middle_of_their_line() {
    let mut stage = Stage::new();
    for factor in FACTORS {
        for (words, size) in [
            ("08", 8.),
            ("08", 10.),
            ("H", 11.),
            ("08", 13.),
            ("H", 14.),
            ("国", 11.),
            ("国", 12.),
            ("国", 13.),
            ("国", 14.),
        ] {
            let draw =
                move |_: &mut Window, _: &mut App| plate(div().text_size(px(size)).child(words));
            let picture = stage.draw(factor, BLACK, Box::new(draw));
            let [_, _, top, bottom] = picture.sides(ON_PLATE, 0.);
            assert_even(
                &format!("{words} in {size}"),
                [0, 0, top, bottom],
                1,
                factor,
            );
        }
    }
}

#[test]
fn a_slider_ends_as_far_out_on_both_sides() {
    let mut stage = Stage::new();
    for factor in FACTORS {
        let mut end = |value: f32| {
            let draw = move |_: &mut Window, cx: &mut App| {
                let state = cx.new(|_| SliderState::new().min(0.).max(1.).default_value(value));
                let slider = div().w(px(100.)).child(Slider::new(&state));
                div().mx(px(20.)).child(slider).into_any_element()
            };
            let picture = stage.draw(factor, BLACK, Box::new(draw));
            let far = |pixel: [u8; 3], from: [u8; 3]| -> u32 {
                (0..3)
                    .map(|at| u32::from(pixel[at].abs_diff(from[at])))
                    .sum()
            };
            let thumb = picture.area(None, |pixel| far(pixel, WHITE) < 200);
            let line = picture.area(None, |pixel| far(pixel, ACCENT) < 60);
            (thumb, line)
        };
        let (first, line) = end(0.);
        let (last, _) = end(1.);
        let device = |length: f32| (length * factor).round() as usize;
        // The line goes from 36 to 136: 16 around everything and 20 beside it.
        let out = [device(36.) - first.x.0, last.x.1 + 1 - device(136.)];
        assert!(out[0].abs_diff(out[1]) <= 1, "{out:?} at {factor}");
        let above = line.y.0 - first.y.0;
        assert_eq!(above, first.y.1 - line.y.1, "at {factor}");
    }
}
