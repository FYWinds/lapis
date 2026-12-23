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
