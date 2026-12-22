//! Lapis lazuli, polished into a ball, and the light along its rim that shows
//! how far one has come.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, BoxShadow, Effect, ImageFrame, IntoElement, RenderImage, Rgba, Window, div,
    img, point, prelude::*, px, radians, rgb, with_effect,
};
use gpui_base::{Easing, transition};
use image::RgbaImage;
use lapis_ui::{ArcLight, motion};

use super::{Place, timed};

/// Drawn by a program once: layered noise for the clouds and the veins, flecks
/// of pyrite, light from the upper right.
const FILE: &[u8] = include_bytes!("../../assets/stone.webp");
/// So much along its edge is not quite solid.
const RIM: f32 = 6.;

/// How much of the rim is lit at the end of the way.
const TURN: f32 = 117.8 / 360.;
const COMES: Duration = Duration::from_millis(1_500);
/// How long it takes to its place beside a step, and the light along the rim.
const MOVES: Duration = Duration::from_millis(900);
/// Towards the user, when all is done.
const NEARS: Duration = Duration::from_millis(700);
const FADES: Duration = Duration::from_millis(420);
const FADES_AFTER: Duration = Duration::from_millis(120);

/// Takes a while.
pub fn load() -> Option<Arc<RenderImage>> {
    let mut picture = image::load_from_memory(FILE).ok()?.into_rgba8();
    fill(&mut picture);
    let (width, height) = picture.dimensions();
    let mut pixels = picture.into_raw();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let frame = ImageFrame::from_bgra(width, height, pixels, Duration::ZERO).ok()?;
    Some(Arc::new(RenderImage::from_frames([frame])))
}

/// Carries the colours of the rim on to the corners. The picture ends in steps,
/// with what its compression left of a soft edge; it is made round when it is
/// drawn, as sharp as the screen is.
fn fill(picture: &mut RgbaImage) {
    let side = picture.width().min(picture.height());
    let middle = side as f32 / 2.;
    let sound = middle - RIM;
    for y in 0..side {
        for x in 0..side {
            let (dx, dy) = (x as f32 + 0.5 - middle, y as f32 + 0.5 - middle);
            let away = dx.hypot(dy);
            if away > sound {
                let on_rim = |by: f32| (middle + by * sound / away) as u32;
                let mut color = *picture.get_pixel(on_rim(dx), on_rim(dy));
                color.0[3] = 0xff;
                picture.put_pixel(x, y, color);
            }
        }
    }
}

/// `at` is how many of the `steps` there are one has come to, none on the
/// first page.
pub fn draw(
    picture: &Arc<RenderImage>,
    came: Instant,
    left: Option<Instant>,
    (at, steps): (usize, usize),
    place: Place,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let is_first = at == 0;
    let moves = || timed(MOVES, motion::EMPHASIZED_OUT);
    let near = transition("stone", if is_first { 1. } else { 0. }, moves(), window, cx);
    let lit = transition("stone-lit", at as f32 / steps as f32, moves(), window, cx);
    let shown = transition(
        "stone-rim",
        if is_first { 0. } else { 1. },
        motion::enter(),
        window,
        cx,
    );
    let arrived = motion::since(came, COMES, motion::EMPHASIZED_OUT, window, cx);
    let (nearing, gone) = left.map_or((0., 0.), |left| {
        let ease = Easing::CubicBezier {
            x1: 0.5,
            y1: 0.,
            x2: 0.75,
            y2: 0.,
        };
        let fades = left + motion::paced(FADES_AFTER);
        (
            motion::since(left, NEARS, ease, window, cx),
            motion::since(fades, FADES, Easing::EaseOut, window, cx),
        )
    });

    let usual = 1. + 0.14 * near;
    let scale = (usual + (2.6 - usual) * nearing) * (0.9 + 0.1 * arrived);
    let away = near * (1. - nearing);
    let side = (0.54 * place.width).min(0.84 * place.height);
    let middle = (
        (0.705 + 0.03 * away) * place.width,
        (0.5 + 0.05 * away) * place.height + 16.,
    );
    let drawn = side * scale;
    let glow = Rgba {
        a: 0.7,
        ..rgb(0x14288c)
    };
    let shadow = BoxShadow {
        color: glow.into(),
        offset: point(px(0.), px(60. * scale)),
        blur_radius: px(60. * scale),
        spread_radius: px(-40. * scale),
        inset: false,
    };
    let stone = div()
        .absolute()
        .left(px(middle.0 - drawn / 2.))
        .top(px(middle.1 - drawn / 2.))
        .size(px(drawn))
        .rounded_full()
        .shadow(vec![shadow])
        .child(img(picture.clone()).size_full().rounded_full())
        .child(ArcLight::new(TURN, lit).opacity(shown));
    let opacity = arrived * (1. - gone);
    if opacity < 1. {
        let turned = radians((-8_f32).to_radians() * (1. - arrived));
        with_effect(stone, Effect::new().opacity(opacity).rotate(turned)).into_any_element()
    } else {
        stone.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stone_is_solid_up_to_where_it_is_cut() {
        let picture = load().expect("a picture");
        let pixels = picture.as_bytes(0).expect("its pixels").as_chunks::<4>().0;
        assert!(pixels.iter().all(|pixel| pixel[3] == 0xff));
    }
}
