//! The background of an item in a row or column while it is hovered, selected or
//! held.
//!
//! Adjacent items touch, so the pointer is always over one of them. The
//! background is drawn slightly smaller than the item, with the same inset at
//! both ends. This separates the backgrounds of two neighbors and keeps the
//! content centered.

use gpui::{
    AnyElement, BoxShadow, Div, Hsla, InteractiveElement, ParentElement, Pixels, SharedString,
    Styled, div, prelude::*, px,
};

/// The default hover group, for elements that do not name their own.
const GROUP: &str = "ground";

/// An item's background. Add it with [`Grounded::ground`].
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
    /// Distance between the edge of an item and its background, so that two
    /// backgrounds are twice as far apart. Layout rounds it to the same whole
    /// number of device pixels everywhere. It is slightly more than one pixel
    /// because at a scale of 150 % one pixel would become a single device pixel,
    /// which is too small to be visible.
    pub const INSET: Pixels = px(1.1);

    /// For items stacked vertically.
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

    /// Also adds the inset at the left and right, for items with neighbors
    /// there or in a panel that is as close at the sides as above and below.
    pub fn all_round(self) -> Self {
        self.beside(Self::INSET)
    }

    /// Sets the inset at the left and right.
    pub fn beside(mut self, room: Pixels) -> Self {
        self.beside = room;
        self
    }

    /// Names the hover group, for other parts of the element that change on
    /// hover.
    pub fn group(mut self, name: impl Into<SharedString>) -> Self {
        self.group = Some(name.into());
        self
    }

    /// The color when idle. Without one the background is invisible.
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

    /// A color drawn over the background in every state.
    pub fn light(mut self, color: Option<Hsla>) -> Self {
        self.light = color;
        self
    }

    /// For an item that has been picked up.
    pub fn shadow(mut self, shadow: Vec<BoxShadow>) -> Self {
        self.shadow = shadow;
        self
    }

    /// Draws a [`focus_ring`](crate::focus_ring) on the edge of the background,
    /// because there is no space around it.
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
            // `group_active` only works on elements with an id.
            Some(color) => layer
                .id(GROUP)
                .group_active(group, move |style| style.bg(color))
                .into_any_element(),
            None => layer.into_any_element(),
        }
    }
}

/// Elements that can have a [`Ground`].
pub trait Grounded: InteractiveElement + ParentElement + Styled {
    /// Adds the background behind all children added after this call.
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
