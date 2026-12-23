//! Finds what is to stand in the middle of something and does not, in physical
//! pixels.

use std::collections::BTreeMap;

use gpui::{DefiniteLength, Edges, LayoutBox, Length, Pixels, Window};

/// A box and the one around it, along one axis.
struct Sides {
    axis: &'static str,
    near: f32,
    far: f32,
    own: f32,
    asked: Length,
    around: f32,
    is_centered: bool,
}

fn sides(one: &LayoutBox, around: &LayoutBox, scale: f32) -> [Sides; 2] {
    let device = |length: Pixels| (length.as_f32() * scale).round();
    let padding = if one.is_absolute {
        Edges::default()
    } else {
        around.padding
    };
    let inset = |border: Pixels, padding: Pixels| device(border) + device(padding);
    let (own, room, border) = (one.bounds, around.bounds, around.border);
    [
        Sides {
            axis: "x",
            near: device(own.left() - room.left()) - inset(border.left, padding.left),
            far: device(room.right() - own.right()) - inset(border.right, padding.right),
            own: device(own.size.width),
            asked: one.size.width,
            around: device(room.size.width),
            is_centered: one.is_centered.width,
        },
        Sides {
            axis: "y",
            near: device(own.top() - room.top()) - inset(border.top, padding.top),
            far: device(room.bottom() - own.bottom()) - inset(border.bottom, padding.bottom),
            own: device(own.size.height),
            asked: one.size.height,
            around: device(room.size.height),
            is_centered: one.is_centered.height,
        },
    ]
}

/// What was off in the last frame, and how often.
///
/// A box with a size of its own has to have the same distance to both sides. It
/// may be a pixel for a line of one or two, for what is as large as the words
/// in it, and where the room is what was left of a row or a share of something.
pub fn uneven(window: &mut Window) -> BTreeMap<String, usize> {
    let scale = window.scale_factor();
    let boxes = window.layout_boxes();
    let is_own = |size: &Length| matches!(size, Length::Definite(DefiniteLength::Absolute(_)));
    let mut found = BTreeMap::new();
    for one in &boxes {
        let Some(around) = one.parent.map(|parent| &boxes[parent]) else {
            continue;
        };
        for sides in sides(one, around, scale) {
            let is_room_fixed = match sides.axis {
                "x" => is_own(&around.size.width),
                _ => !matches!(
                    around.size.height,
                    Length::Definite(DefiniteLength::Fraction(_))
                ),
            };
            let is_fixed = is_own(&sides.asked) && is_room_fixed && sides.own > 2.;
            let allowed = if is_fixed { 0. } else { 1. };
            if sides.is_centered && (sides.near - sides.far).abs() > allowed {
                let Sides {
                    axis,
                    near,
                    far,
                    own,
                    asked,
                    around,
                    ..
                } = sides;
                let what = format!("{axis}: {near} and {far} beside {own} ({asked:?}) in {around}");
                *found.entry(what).or_default() += 1;
            }
        }
    }
    found
}
