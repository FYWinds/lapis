//! The curve of the equalizer. It goes through every point the user has set and
//! never past one: a bump between two bands would promise what is not heard.

use gpui::{
    App, Bounds, ContentMask, Hsla, IntoElement, LineCap, LineJoin, PathBuilder, PathStyle, Pixels,
    Point, StrokeOptions, Window, canvas, linear_color_stop, linear_gradient, point, prelude::*,
    px,
};
use lapis_store::settings::{BANDS, MAX_BAND_GAIN};

/// Where a band is, as a part of the width.
pub fn across(band: usize) -> f32 {
    (band as f32 + 0.5) / BANDS as f32
}

/// Where a gain is, as a part of the height.
pub fn down(gain: f32) -> f32 {
    (MAX_BAND_GAIN - gain) / (2. * MAX_BAND_GAIN)
}

/// The gain at a part of the height, and the band at one of the width.
pub fn at(x: f32, y: f32) -> (usize, f32) {
    let band = (x * BANDS as f32).clamp(0., (BANDS - 1) as f32);
    (band as usize, MAX_BAND_GAIN * (1. - 2. * y))
}

/// How much the curve rises by the control point after each of the points; it
/// has fallen by the same at the one before. The harmonic mean of what is on
/// either side keeps it between its neighbours.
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

/// Fills what is between the curve and zero: the further from it, the denser.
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
    // A gradient has two colours and spans the whole of its path.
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

/// `line` and `fill` are colours; the fill is thinned out towards zero.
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

/// How high the plot is in a window of this height.
pub fn height(window: Pixels) -> Pixels {
    (window * 0.36).clamp(px(196.), px(280.))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_curve_never_goes_past_a_point() {
        let settings: [[f32; BANDS]; 4] = [
            [5., 4., 2.5, 0.5, -1.5, -1., 1.5, 3.5, 4.5, 5.],
            [12., -12., 12., -12., 12., -12., 12., -12., 12., -12.],
            [0., 0., 0., 12., 12., 11.5, -12., -12., 0., 0.5],
            [-12., -11.5, 12., 12., 0., 0., 0.5, 12., 11.5, -12.],
        ];
        for gains in settings {
            for (band, (leaving, coming)) in controls(&gains).into_iter().enumerate() {
                let (from, to) = (gains[band], gains[band + 1]);
                let mut before = from;
                for step in 0..=100 {
                    let t = step as f32 / 100.;
                    let s = 1. - t;
                    let gain = s * s * s * from
                        + 3. * s * s * t * leaving
                        + 3. * s * t * t * coming
                        + t * t * t * to;
                    let goes_on = (gain - before) * (to - from) >= -1e-3;
                    assert!(goes_on, "{gains:?} turns back after band {band}");
                    before = gain;
                }
                assert!((before - to).abs() < 1e-3);
            }
        }
    }
}
