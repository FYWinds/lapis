//! What lies behind something in a row or a column while it is pointed at,
//! chosen or held.
//!
//! Neighbours meet, so that the pointer is always over one of them. What is
//! drawn stays a little inside of that, the same at both ends: the grounds of
//! two neighbours stand apart, and what is in them stays in their middle.

use gpui::{
    AnyElement, BoxShadow, Div, Hsla, InteractiveElement, ParentElement, Pixels, SharedString,
    Styled, div, prelude::*, px,
};

/// What an element goes by that has no name of its own for what is in it.
const GROUP: &str = "ground";

/// Goes behind an element with [`Grounded::ground`].
pub struct Ground {
    radius: Pixels,
    beside: Pixels,
    group: Option<SharedString>,
    rest: Option<Hsla>,
    hover: Option<Hsla>,
    pressed: Option<Hsla>,
    light: Option<Hsla>,
    shadow: Vec<BoxShadow>,
    ring: Option<Div>,
}

impl Ground {
    /// Between an edge and the ground, so that two grounds stand twice this
    /// apart. Layout makes the same whole number of device pixels of it
    /// everywhere. It is a little over one pixel for the scale of 150 %, where
    /// one would become a single device pixel and too little to be seen.
    pub const INSET: Pixels = px(1.1);

    /// For one of several above each other.
    pub fn new(radius: Pixels) -> Self {
        Self {
            radius,
            beside: px(0.),
            group: None,
            rest: None,
            hover: None,
            pressed: None,
            light: None,
            shadow: Vec::new(),
            ring: None,
        }
    }

    /// Stays off the edges at the left and the right as well: there are others
    /// beside it, or a panel as close as above and below.
    pub fn all_round(self) -> Self {
        self.beside(Self::INSET)
    }

    /// Stays so far off the edges at the left and the right.
    pub fn beside(mut self, room: Pixels) -> Self {
        self.beside = room;
        self
    }

    /// Names the element for whatever else in it changes under the pointer.
    pub fn group(mut self, name: impl Into<SharedString>) -> Self {
        self.group = Some(name.into());
        self
    }

    /// What it looks like by itself. Without a colour it is not seen.
    pub fn rest(mut self, color: impl Into<Option<Hsla>>) -> Self {
        self.rest = color.into();
        self
    }

    pub fn hover(mut self, color: Hsla) -> Self {
        self.hover = Some(color);
        self
    }

    pub fn pressed(mut self, color: Hsla) -> Self {
        self.pressed = Some(color);
        self
    }

    /// Lies over it, whatever it looks like.
    pub fn light(mut self, color: Option<Hsla>) -> Self {
        self.light = color;
        self
    }

    /// For something that was lifted.
    pub fn shadow(mut self, shadow: Vec<BoxShadow>) -> Self {
        self.shadow = shadow;
        self
    }

    /// Takes a [`focus_ring`](crate::focus_ring) on its edge: around it there
    /// is no room.
    pub fn ring(mut self, ring: Option<Div>) -> Self {
        self.ring = ring;
        self
    }

    fn draw(self, group: Option<SharedString>) -> AnyElement {
        let (radius, hover, pressed) = (self.radius, self.hover, self.pressed);
        let layer = div()
            .absolute()
            .top(Self::INSET)
            .bottom(Self::INSET)
            .left(self.beside)
            .right(self.beside)
            .rounded(radius)
            .when_some(self.rest, |layer, color| layer.bg(color))
            .when(!self.shadow.is_empty(), |layer| layer.shadow(self.shadow))
            .children(self.light.map(|color| {
                let light = div().absolute().inset_0().rounded(radius);
                light.bg(color)
            }))
            .children(self.ring.map(|ring| ring.inset_0().rounded(radius)));
        let Some(group) = group else {
            return layer.into_any_element();
        };
        let layer = layer.when_some(hover, |layer, color| {
            layer.group_hover(group.clone(), move |style| style.bg(color))
        });
        match pressed {
            // Only what has a name is told that it is pressed.
            Some(color) => layer
                .id(GROUP)
                .group_active(group, move |style| style.bg(color))
                .into_any_element(),
            None => layer.into_any_element(),
        }
    }
}

/// Something that lies on a [`Ground`].
pub trait Grounded: InteractiveElement + ParentElement + Styled {
    /// Puts it behind everything that is added from here on.
    fn ground(self, ground: Ground) -> Self {
        let reacts = ground.hover.is_some() || ground.pressed.is_some();
        let group = (ground.group.clone()).or_else(|| reacts.then_some(GROUP.into()));
        let element = match group.clone() {
            Some(group) => self.group(group),
            None => self,
        };
        element.relative().child(ground.draw(group))
    }
}

impl<E: InteractiveElement + ParentElement + Styled> Grounded for E {}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{Context, Modifiers, Render, TestAppContext, Window, point, rgb, size};

    use super::*;

    const ABOVE: f32 = 3.3;
    const HEIGHT: f32 = 37.;
    const COUNT: usize = 6;

    struct List {
        clicked: Rc<RefCell<Vec<usize>>>,
    }

    fn color() -> Hsla {
        rgb(0x336699).into()
    }

    impl Render for List {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let rows = (0..COUNT).map(|at| {
                let clicked = self.clicked.clone();
                div()
                    .id(at)
                    .w(px(100.))
                    .h(px(HEIGHT))
                    .ground(Ground::new(px(8.)).rest(color()).hover(color()))
                    .on_click(move |_, _, _| clicked.borrow_mut().push(at))
            });
            div().absolute().top(px(ABOVE)).children(rows)
        }
    }

    #[gpui::test]
    fn neighbours_meet_and_their_grounds_stand_apart(cx: &mut TestAppContext) {
        let clicked = Rc::<RefCell<Vec<usize>>>::default();
        let (_, cx) = cx.add_window_view(|_, _| List {
            clicked: clicked.clone(),
        });
        cx.simulate_resize(size(px(200.), px(400.)));
        cx.update(|window, _| crate::center_exactly(window));
        for (scale, inset) in [(1., 1.), (1.25, 1.), (1.5, 2.), (1.875, 2.), (2., 2.)] {
            cx.simulate_scale_factor_change(scale);
            cx.run_until_parked();
            let row = cx.update(|window, _| window.box_length(px(HEIGHT)).as_f32() * scale);
            let above = (ABOVE * scale).round();
            let mut drawn: Vec<_> = cx.update(|window, _| {
                (window.painted_quads().iter())
                    .filter(|quad| quad.background == color().into())
                    .map(|quad| (quad.bounds.top().0, quad.bounds.bottom().0))
                    .collect()
            });
            // Round ones are painted in several parts.
            drawn.dedup();
            let wanted: Vec<_> = (0..COUNT)
                .map(|at| above + at as f32 * row)
                .map(|top| (top + inset, top + row - inset))
                .collect();
            assert_eq!(drawn, wanted, "at {scale}");

            // At the last pixel of each and at the first one of the next.
            clicked.borrow_mut().clear();
            for at in 1..COUNT {
                let edge = above + at as f32 * row;
                for y in [edge - 0.5, edge + 0.5] {
                    cx.simulate_click(point(px(50.), px(y / scale)), Modifiers::none());
                }
            }
            let each: Vec<_> = (1..COUNT).flat_map(|at| [at - 1, at]).collect();
            assert_eq!(*clicked.borrow(), each, "at {scale}");
        }
    }
}
