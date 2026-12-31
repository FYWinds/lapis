//! Drawings of a crossfade between two songs, and of the available fade curves.

use std::f32::consts::FRAC_PI_2;

use gpui::{
    App, Bounds, Hsla, IntoElement, LineCap, LineJoin, PathBuilder, PathStyle, Pixels,
    StrokeOptions, Window, canvas, div, point, prelude::*, px,
};
use lapis_store::settings::FadeCurve;
use lapis_ui::ActiveTheme;

use crate::text::settings_playback as text;

/// The number of segments a curve is drawn with.
const PIECES: usize = 40;
/// The width of the drawing in seconds.
const SPAN: f32 = 22.;
const HEIGHT: f32 = 112.;

pub const NUMBERS: usize = PIECES + 2;
/// The length of the overlap in seconds, followed by the loudness of the next
/// song along the fade.
pub type Shape = [f32; NUMBERS];

pub fn shape(seconds: u8, curve: FadeCurve) -> Shape {
    std::array::from_fn(|index| match index.checked_sub(1) {
        None => seconds.into(),
        Some(piece) => loudness(curve, piece as f32 / PIECES as f32),
    })
}

/// The loudness of the incoming song. The outgoing one uses the same curve in
/// reverse.
fn loudness(curve: FadeCurve, at: f32) -> f32 {
    match curve {
        FadeCurve::EqualPower => (at * FRAC_PI_2).sin(),
        FadeCurve::Linear => at,
        FadeCurve::Smooth => at * at * (3. - 2. * at),
        FadeCurve::Decibel if at <= 0. => 0.,
        FadeCurve::Decibel => 10_f32.powf(-36. * (1. - at) / 20.),
    }
}

/// The height of a bar, from 0.4 to 1. The same bar always gets the same height.
fn noise(bar: usize, song: usize) -> f32 {
    let wild = (bar as f64 * 12.9898 + song as f64 * 7.).sin() * 43_758.545_3;
    (0.4 + 0.6 * (wild - wild.floor())) as f32
}

fn stroke(width: f32) -> PathBuilder {
    PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
        line_width: width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..StrokeOptions::default()
    }))
}

fn paint(path: PathBuilder, color: Hsla, window: &mut Window) {
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

struct Colors {
    /// The outgoing song, then the incoming one.
    bars: [Hsla; 2],
    lines: [Hsla; 2],
    cut: Hsla,
}

fn paint_songs(shape: &Shape, colors: &Colors, bounds: Bounds<Pixels>, window: &mut Window) {
    let width = bounds.size.width.as_f32();
    let (middle, half) = (HEIGHT / 2. - 4., HEIGHT / 2. - 16.);
    let place = |x: f32, y: f32| bounds.origin + point(px(x), px(y));
    let seconds = shape[0];
    let overlap = seconds * width / SPAN;
    let (from, to) = ((width - overlap) / 2., (width + overlap) / 2.);
    let loudness = |at: f32| {
        let at = at.clamp(0., 1.) * PIECES as f32;
        let piece = (at as usize).min(PIECES - 1);
        let (one, next) = (shape[piece + 1], shape[piece + 2]);
        one + (next - one) * (at - piece as f32)
    };
    let of_song = |song: usize, x: f32| {
        let is_first = song == 0;
        if overlap <= 0. {
            return f32::from(u8::from(is_first == (x < width / 2.)));
        }
        loudness(if is_first { to - x } else { x - from } / overlap)
    };

    let mut bars = [stroke(2.5), stroke(2.5)];
    let mut x = 3.;
    let mut bar = 0;
    while x < width - 1. {
        // While the songs overlap, the bars alternate between them.
        let song = if x > from && x < to {
            bar % 2
        } else {
            usize::from(x >= width / 2.)
        };
        // The bars are highest at the transition to emphasise it.
        let swell = 0.72 + 0.28 * ((x - width / 2.) / 100.).cos();
        let height = half * noise(bar, song) * swell * of_song(song, x);
        if height > 0.6 {
            bars[song].move_to(place(x, middle - height));
            bars[song].line_to(place(x, middle + height));
        }
        x += 5.;
        bar += 1;
    }
    for (bars, color) in bars.into_iter().zip(colors.bars) {
        paint(bars, color, window);
    }

    if overlap <= 0. {
        let mut cut = PathBuilder::stroke(px(1.)).dash_array(&[px(3.), px(4.)]);
        cut.move_to(place(width / 2., 6.));
        cut.line_to(place(width / 2., HEIGHT - 14.));
        return paint(cut, colors.cut, window);
    }
    let top = middle - half - 4.;
    let low = middle - 4.;
    for (song, color) in colors.lines.into_iter().enumerate() {
        let mut line = stroke(1.5);
        line.move_to(if song == 0 {
            place(0., top)
        } else {
            place(from, low)
        });
        for piece in 0..=PIECES {
            let x = from + overlap * piece as f32 / PIECES as f32;
            line.line_to(place(x, low - half * of_song(song, x)));
        }
        if song == 1 {
            line.line_to(place(width, top));
        }
        paint(line, color, window);
    }
}

/// `is_on` is whether an overlap is set, even if the drawing is still animating.
pub fn songs(shape: Shape, is_on: bool, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let colors = Colors {
        bars: [
            theme.ink(0.26),
            if is_on {
                theme.accent.opacity(0.55)
            } else {
                theme.ink(0.14)
            },
        ],
        lines: [theme.text_secondary, theme.accent],
        cut: theme.track,
    };
    let drawing = canvas(
        |_, _, _| {},
        move |bounds, (), window, _| paint_songs(&shape, &colors, bounds, window),
    );
    div()
        .relative()
        .h(px(128.))
        .pt(px(8.))
        .px(px(16.))
        .child(drawing.w_full().h(px(HEIGHT)))
        .child(
            div()
                .absolute()
                .left(px(16.))
                .right(px(16.))
                .bottom(px(8.))
                .flex()
                .justify_between()
                .text_size(theme.text_caption)
                .text_color(theme.text_tertiary)
                .child(text::drawing_this())
                .child(text::drawing_next()),
        )
}

/// A small drawing of one curve, with the incoming song on top of the outgoing
/// one.
pub fn curve(curve: FadeCurve, is_chosen: bool, cx: &App) -> impl IntoElement + use<> {
    const STEPS: usize = 20;
    let theme = cx.theme();
    let colors = [
        theme.ink(0.28),
        if is_chosen {
            theme.accent
        } else {
            theme.text_secondary
        },
    ];
    let lines = canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            for (comes, color) in [false, true].into_iter().zip(colors) {
                let mut line = stroke(2.);
                for step in 0..=STEPS {
                    let at = step as f32 / STEPS as f32;
                    let loudness = loudness(curve, if comes { at } else { 1. - at });
                    let to = point(px(2. + 52. * at), px(26. - 22. * loudness));
                    if step == 0 {
                        line.move_to(bounds.origin + to);
                    } else {
                        line.line_to(bounds.origin + to);
                    }
                }
                paint(line, color, window);
            }
        },
    )
    .w(px(56.))
    .h(px(30.));
    div().flex().justify_center().child(lines)
}
