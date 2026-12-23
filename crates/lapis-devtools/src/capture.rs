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
