//! The curve of the equalizer. It passes through every point the user has set
//! and never overshoots: a bump between two bands would show a gain that is not
//! applied.

use gpui::{
    App, Bounds, ContentMask, Hsla, IntoElement, LineCap, LineJoin, PathBuilder, PathStyle, Pixels,
    Point, StrokeOptions, Window, canvas, linear_color_stop, linear_gradient, point, prelude::*,
    px,
};
use lapis_store::settings::{BANDS, MAX_BAND_GAIN};

/// The horizontal position of a band, as a fraction of the width.
pub fn across(band: usize) -> f32 {
    (band as f32 + 0.5) / BANDS as f32
}

/// The vertical position of a gain, as a fraction of the height.
pub fn down(gain: f32) -> f32 {
    (MAX_BAND_GAIN - gain) / (2. * MAX_BAND_GAIN)
}

/// The band and the gain at a position, given as fractions of the width and the
/// height.
pub fn at(x: f32, y: f32) -> (usize, f32) {
    let band = (x * BANDS as f32).clamp(0., (BANDS - 1) as f32);
    (band as usize, MAX_BAND_GAIN * (1. - 2. * y))
}

/// The difference in gain between each point and its control points: the one
/// after it is higher by this amount, the one before it lower. The harmonic mean
/// of the slopes on either side keeps the curve between neighboring points.
fn rises(gains: &[f32; BANDS]) -> [f32; BANDS] {
    std::array::from_fn(|band| {
        if band == 0 || band == BANDS - 1 {
            return 0.;
        }
        let before = gains[band] - gains[band - 1];
        let after = gains[band + 1] - gains[band];
        if before * after <= 0. {
            0.
        } else {
            2. * before * after / (before + after) / 3.
        }
    })
}

/// The gains of the two control points between each band and the next.
fn controls(gains: &[f32; BANDS]) -> [(f32, f32); BANDS - 1] {
    let rises = rises(gains);
    std::array::from_fn(|band| (gains[band] + rises[band], gains[band + 1] - rises[band + 1]))
}

fn draw(path: &mut PathBuilder, gains: &[f32; BANDS], bounds: Bounds<Pixels>) {
    let place = |x: f32, gain: f32| -> Point<Pixels> {
        bounds.origin + point(bounds.size.width * x, bounds.size.height * down(gain))
    };
    path.move_to(place(0., gains[0]));
    path.line_to(place(across(0), gains[0]));
    let third = 1. / BANDS as f32 / 3.;
    for (band, (leaving, coming)) in controls(gains).into_iter().enumerate() {
        path.cubic_bezier_to(
            place(across(band + 1), gains[band + 1]),
            place(across(band) + third, leaving),
            place(across(band + 1) - third, coming),
        );
    }
    path.line_to(place(1., gains[BANDS - 1]));
}

/// Fills the area between the curve and zero. The color gets denser with the
/// distance from zero.
fn paint_area(gains: &[f32; BANDS], color: Hsla, bounds: Bounds<Pixels>, window: &mut Window) {
    const FAINT: f32 = 0.05;
    const DENSE: f32 = 0.6;
    let highest = gains.iter().copied().fold(0., f32::max);
    let lowest = gains.iter().copied().fold(0., f32::min);
    let tall = highest - lowest;
    if tall <= 0. {
        return;
    }
    let zero = bounds.top() + bounds.size.height * down(0.);
    let shade = |gain: f32| {
        let dense = FAINT + (DENSE - FAINT) * gain.abs() / MAX_BAND_GAIN;
        color.opacity(dense)
    };
    let middle = highest / tall;
    let halves = [
        (
            Bounds::from_corners(bounds.origin, point(bounds.right(), zero)),
            linear_color_stop(shade(highest), 0.),
            linear_color_stop(shade(0.), middle),
        ),
        (
            Bounds::from_corners(point(bounds.left(), zero), bounds.bottom_right()),
            linear_color_stop(shade(0.), middle),
            linear_color_stop(shade(lowest), 1.),
        ),
    ];
    // A gradient has only two colors and spans its whole path, so each half is
    // painted separately, with the path clipped to it.
    for ((half, from, to), gain) in halves.into_iter().zip([highest, lowest]) {
        if gain == 0. {
            continue;
        }
        let mut area = PathBuilder::fill();
        draw(&mut area, gains, bounds);
        area.line_to(point(bounds.right(), zero));
        area.line_to(point(bounds.left(), zero));
        area.close();
        if let Ok(area) = area.build() {
            window.with_content_mask(Some(ContentMask { bounds: half }), |window| {
                window.paint_path(area, linear_gradient(180., from, to));
            });
        }
    }
}

/// `line` and `fill` are colors. The fill gets fainter towards zero.
pub fn curve(gains: [f32; BANDS], line: Hsla, fill: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _: &mut App| {
            if !fill.is_transparent() {
                paint_area(&gains, fill, bounds, window);
            }
            let mut path = PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
                line_width: 2.5,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..StrokeOptions::default()
            }));
            draw(&mut path, &gains, bounds);
            if let Ok(path) = path.build() {
                window.paint_path(path, line);
            }
        },
    )
    .absolute()
    .size_full()
}

/// The height of the plot for a window of this height.
pub fn height(window: Pixels) -> Pixels {
    (window * 0.36).clamp(px(196.), px(280.))
}
