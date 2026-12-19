//! Turns a rendered window into the picture attached to a feedback item: the
//! picked region with some surroundings and a frame drawn around it.

use std::io::Cursor;

/// A rectangle in device pixels of the window image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Capture {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Width of the frame drawn around the picked region, in device pixels.
const FRAME: u32 = 2;
const FRAME_COLOR: [u8; 4] = [0xff, 0x2e, 0x93, 0xff];

/// Crops `focus` and its surroundings out of a tightly packed BGRA image and
/// draws a frame just outside `focus`.
///
/// The crop keeps `margin` pixels on every side of `focus` and is at least
/// `min` (width, height) large where the image allows, so that a small region
/// still shows what is around it.
///
/// `None` when the buffer does not match the stated size or `focus` lies
/// outside the image.
pub fn crop_png(
    bgra: &[u8],
    width: u32,
    height: u32,
    focus: Region,
    margin: u32,
    min: (u32, u32),
) -> Option<Capture> {
    if bgra.len() != width as usize * height as usize * 4 {
        return None;
    }
    let focus_right = focus.x.checked_add(focus.width)?.min(width);
    let focus_bottom = focus.y.checked_add(focus.height)?.min(height);
    if focus.x >= focus_right || focus.y >= focus_bottom {
        return None;
    }
    let (left, right) = span(focus.x, focus_right, margin, min.0, width);
    let (top, bottom) = span(focus.y, focus_bottom, margin, min.1, height);
    let (crop_width, crop_height) = (right - left, bottom - top);

    let mut rgba = Vec::with_capacity(crop_width as usize * crop_height as usize * 4);
    for y in top..bottom {
        let row = (y as usize * width as usize + left as usize) * 4;
        for pixel in bgra[row..row + crop_width as usize * 4].as_chunks::<4>().0 {
            rgba.extend_from_slice(&[pixel[2], pixel[1], pixel[0], 0xff]);
        }
    }

    // The frame occupies the ring of `FRAME` pixels around `focus`, so it
    // covers none of the picked region itself.
    let ring_left = focus.x.saturating_sub(FRAME).max(left);
    let ring_top = focus.y.saturating_sub(FRAME).max(top);
    let ring_right = focus_right.saturating_add(FRAME).min(right);
    let ring_bottom = focus_bottom.saturating_add(FRAME).min(bottom);
    for y in ring_top..ring_bottom {
        for x in ring_left..ring_right {
            let inside = x >= focus.x && x < focus_right && y >= focus.y && y < focus_bottom;
            if !inside {
                let at = ((y - top) as usize * crop_width as usize + (x - left) as usize) * 4;
                rgba[at..at + 4].copy_from_slice(&FRAME_COLOR);
            }
        }
    }

    let image = image::RgbaImage::from_raw(crop_width, crop_height, rgba)?;
    let mut png = Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).ok()?;
    Some(Capture {
        png: png.into_inner(),
        width: crop_width,
        height: crop_height,
    })
}

/// One axis of the crop: `[start, end)` around the focus, at least `min` long
/// where `limit` allows.
fn span(focus_start: u32, focus_end: u32, margin: u32, min: u32, limit: u32) -> (u32, u32) {
    let mut start = focus_start.saturating_sub(margin);
    let mut end = focus_end.saturating_add(margin).min(limit);
    let missing = min.min(limit).saturating_sub(end - start);
    // Grow evenly; what one side cannot take at the edge goes to the other.
    let before = (missing / 2).min(start);
    start -= before;
    let after = (missing - before).min(limit - end);
    end += after;
    start -= (missing - before - after).min(start);
    (start, end)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 12x10 image whose pixel at (x, y) is B=x, G=y, R=200.
    fn image() -> (Vec<u8>, u32, u32) {
        let (width, height) = (12u32, 10u32);
        let mut bgra = Vec::new();
        for y in 0..height {
            for x in 0..width {
                bgra.extend_from_slice(&[x as u8, y as u8, 200, 255]);
            }
        }
        (bgra, width, height)
    }

    fn decode(capture: &Capture) -> image::RgbaImage {
        image::load_from_memory_with_format(&capture.png, image::ImageFormat::Png)
            .unwrap()
            .to_rgba8()
    }

    #[test]
    fn crop_keeps_the_region_and_frames_it() {
        let (bgra, width, height) = image();
        let focus = Region {
            x: 4,
            y: 3,
            width: 3,
            height: 2,
        };
        let capture = crop_png(&bgra, width, height, focus, 3, (0, 0)).unwrap();
        assert_eq!((capture.width, capture.height), (9, 8));

        let decoded = decode(&capture);
        // The crop starts at (1, 0) of the source. Inside the region the
        // source pixels are untouched, with red and blue back in RGBA order.
        assert_eq!(decoded.get_pixel(3, 3).0, [200, 3, 4, 255]);
        assert_eq!(decoded.get_pixel(5, 4).0, [200, 4, 6, 255]);
        // Two pixels of frame on every side of the region.
        for (x, y) in [(1, 1), (2, 3), (6, 4), (7, 6), (3, 2), (5, 6)] {
            assert_eq!(
                decoded.get_pixel(x, y).0,
                FRAME_COLOR,
                "frame at ({x}, {y})"
            );
        }
        // Beyond the frame the surroundings show.
        assert_eq!(decoded.get_pixel(0, 0).0, [200, 0, 1, 255]);
        assert_eq!(decoded.get_pixel(8, 7).0, [200, 7, 9, 255]);
    }

    #[test]
    fn crop_is_clamped_at_the_image_edge() {
        let (bgra, width, height) = image();
        let focus = Region {
            x: 0,
            y: 8,
            width: 30,
            height: 30,
        };
        let capture = crop_png(&bgra, width, height, focus, 5, (0, 0)).unwrap();
        // Columns 0..12, rows 3..10.
        assert_eq!((capture.width, capture.height), (12, 7));
        let decoded = decode(&capture);
        assert_eq!(decoded.get_pixel(0, 5).0, [200, 8, 0, 255]);
        // The frame above the region is there; the other three sides fell off the image.
        assert_eq!(decoded.get_pixel(4, 4).0, FRAME_COLOR);
        assert_eq!(decoded.get_pixel(11, 6).0, [200, 9, 11, 255]);
    }

    #[test]
    fn a_small_region_gets_enough_surroundings() {
        let (bgra, width, height) = image();
        // In the middle: grows evenly, columns 2..10 and rows 2..8.
        let middle = crop_png(
            &bgra,
            width,
            height,
            Region {
                x: 5,
                y: 4,
                width: 2,
                height: 2,
            },
            1,
            (8, 6),
        )
        .unwrap();
        assert_eq!((middle.width, middle.height), (8, 6));
        assert_eq!(decode(&middle).get_pixel(0, 0).0, [200, 2, 2, 255]);
        // In a corner: what cannot grow past the edge grows the other way.
        let corner = crop_png(
            &bgra,
            width,
            height,
            Region {
                x: 0,
                y: 0,
                width: 2,
                height: 2,
            },
            1,
            (8, 6),
        )
        .unwrap();
        assert_eq!((corner.width, corner.height), (8, 6));
        assert_eq!(decode(&corner).get_pixel(7, 5).0, [200, 5, 7, 255]);
        // Asking for more than the image has gives the whole image.
        let all = crop_png(
            &bgra,
            width,
            height,
            Region {
                x: 10,
                y: 8,
                width: 1,
                height: 1,
            },
            0,
            (50, 50),
        )
        .unwrap();
        assert_eq!((all.width, all.height), (12, 10));
    }

    #[test]
    fn nonsense_input_is_refused() {
        let (bgra, width, height) = image();
        let anywhere = Region {
            x: 1,
            y: 1,
            width: 2,
            height: 2,
        };
        assert_eq!(
            crop_png(&bgra[4..], width, height, anywhere, 1, (0, 0)),
            None
        );
        assert_eq!(
            crop_png(
                &bgra,
                width,
                height,
                Region {
                    x: 12,
                    y: 0,
                    width: 4,
                    height: 4
                },
                1,
                (0, 0)
            ),
            None
        );
        assert_eq!(
            crop_png(
                &bgra,
                width,
                height,
                Region {
                    x: 2,
                    y: 2,
                    width: 0,
                    height: 5
                },
                1,
                (0, 0)
            ),
            None
        );
    }
}
