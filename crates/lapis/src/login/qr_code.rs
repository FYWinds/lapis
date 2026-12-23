//! Draws a QR code: small squares with round corners, and three round frames
//! for the corners by which a camera finds it.

use std::rc::Rc;

use gpui::{
    BorderStyle, Bounds, Hsla, IntoElement, Styled as _, canvas, fill, point, quad, size,
    transparent_black,
};
use qrcode::{EcLevel, types::Color};

/// How much of its place a square fills, and how round its corners are.
const SQUARE: f32 = 0.92;
const ROUND: f32 = 0.21;
/// The side of a corner frame, in squares.
const FRAME: usize = 7;

pub struct QrCode {
    /// Squares along one side.
    side: usize,
    /// Row by row, without those of the corner frames.
    dark: Vec<bool>,
}

impl QrCode {
    /// `None` if that is too much for a code.
    pub fn new(content: &str) -> Option<Self> {
        let code = qrcode::QrCode::with_error_correction_level(content, EcLevel::M).ok()?;
        let side = code.width();
        let dark = code.to_colors().into_iter().enumerate();
        let dark = dark
            .map(|(index, color)| {
                color == Color::Dark && !in_frame(index % side, index / side, side)
            })
            .collect();
        Some(Self { side, dark })
    }

    /// Fills its parent, which has to be square and light, and have some room
    /// around it.
    pub fn draw(self: Rc<Self>, ink: Hsla) -> impl IntoElement {
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let unit = bounds.size.width / self.side as f32;
                let place = |x: f32, y: f32, side: f32| Bounds {
                    origin: bounds.origin + point(unit * x, unit * y),
                    size: size(unit * side, unit * side),
                };
                let inset = (1. - SQUARE) / 2.;
                for (index, _) in self.dark.iter().enumerate().filter(|(_, dark)| **dark) {
                    let (x, y) = (index % self.side, index / self.side);
                    let square = place(x as f32 + inset, y as f32 + inset, SQUARE);
                    window.paint_quad(fill(square, ink).corner_radii(unit * ROUND));
                }
                let far = (self.side - FRAME) as f32;
                for (x, y) in [(0., 0.), (far, 0.), (0., far)] {
                    window.paint_quad(quad(
                        place(x, y, FRAME as f32),
                        unit * 2.4,
                        transparent_black(),
                        unit,
                        ink,
                        BorderStyle::Solid,
                    ));
                    window.paint_quad(fill(place(x + 2., y + 2., 3.), ink).corner_radii(unit));
                }
            },
        )
        .size_full()
    }
}

fn in_frame(x: usize, y: usize, side: usize) -> bool {
    let near = |at: usize| at < FRAME;
    let far = |at: usize| at + FRAME >= side;
    (near(x) && near(y)) || (far(x) && near(y)) || (near(x) && far(y))
}
