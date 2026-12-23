//! Draws a QR code with rounded modules and rounded finder patterns.

use std::rc::Rc;

use gpui::{
    BorderStyle, Bounds, Hsla, IntoElement, Styled as _, canvas, fill, point, quad, size,
    transparent_black,
};
use qrcode::{EcLevel, types::Color};

/// Side and corner radius of a drawn module, relative to its cell.
const SQUARE: f32 = 0.92;
const ROUND: f32 = 0.21;
/// Side of a finder pattern, in modules.
const FRAME: usize = 7;

pub struct QrCode {
    /// Modules along one side.
    side: usize,
    /// Row by row, without the modules of the finder patterns.
    dark: Vec<bool>,
}

impl QrCode {
    /// Returns `None` if the content is too long for a QR code.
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

    /// Fills its parent, which has to be square and light and needs a margin
    /// around the code.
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
