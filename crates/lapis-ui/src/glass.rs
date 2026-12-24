//! The glass material of all floating elements: the sidebar, the player bar,
//! the capsules of the top bar, menus, tooltips, messages and dialogs. Blocks
//! inside a page are not glass; they use [`Theme::ink`].
//!
//! All parameters of the material are defined in [`GlassTheme::new`].

use gpui::{
    App, Backdrop, BackdropShadow, Bleed, Corners, DispatchPhase, Effect, Entity, Hsla,
    IntoElement, LightTrail, LinearMask, Mirror, MouseDownEvent, MouseUpEvent, Outline, Pixels,
    Point, Radians, Refraction, RenderOnce, Rim, Surroundings, Touch, Window, canvas, div, hsla,
    linear_color_stop, linear_gradient, mask_stop, point, prelude::*, px, with_effect,
};
use gpui_base::transition;

use crate::focus::{PRESSED, focus_of, focus_ring};
use crate::metrics::TOP_BAR;
use crate::{ActiveTheme, Appearance, Theme, motion};

/// How a piece of glass changes the backdrop.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlassBody {
    /// Standard deviation of the blur.
    pub blur: Pixels,
    /// Standard deviation of the blur at the edge.
    pub edge_blur: Pixels,
    pub saturation: f32,
    /// The colors that black and white in the backdrop are mapped to. A
    /// narrower range makes text easier to read. They depend only on the theme,
    /// never on the backdrop.
    pub black: f32,
    pub white: f32,
    /// How much bright areas of the backdrop are dimmed, so that dark glass
    /// stays dark over a white cover. From 0 to 0.5.
    pub compression: f32,
    /// Width of the bevel, and how far it displaces the backdrop at the edge.
    /// Much more than a quarter of the width visibly stretches text.
    pub bevel: Pixels,
    pub bend: Pixels,
    /// Width of the strip along the edge that mirrors the backdrop, and how far
    /// inside the mirrored area is.
    pub mirror: Pixels,
    pub mirrored: Pixels,
}

/// The light on the edge of the glass, from above and from below.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlassLight {
    pub above: f32,
    pub below: f32,
    /// Brightness of the line at the edge, and how much of it is left in the
    /// glow behind it.
    pub line: f32,
    pub glow: f32,
}

/// The progress light in the glass of the player bar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlassTrail {
    /// Whiteness of the line, and of its leading end.
    pub white: f32,
    pub tip: f32,
    /// Color of the part that has not been played.
    pub groove: Hsla,
    /// Brightness of the narrow glow on both sides of the edge.
    pub halo: f32,
    /// Brightness of the wide glow in the glass, how much it adds to dark areas
    /// and up to which brightness, and how strongly it tints light areas.
    pub glow: f32,
    pub lift: f32,
    pub ceiling: f32,
    pub shade: f32,
}

/// The parameters of all glass in one appearance.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlassTheme {
    /// Capsules, menus, tooltips, messages.
    pub small: GlassBody,
    /// The sidebar and the player bar. Covers and text that pass under them
    /// stay recognizable.
    pub large: GlassBody,
    /// Darkens glass in light surroundings and lightens it in dark ones.
    pub darken: f32,
    pub lighten: f32,
    /// Tint of glass without a backing.
    pub fill: Hsla,
    /// The color of glass over an empty window, for [`Glass::backing`].
    pub ground: Hsla,
    pub light: GlassLight,
    pub trail: GlassTrail,
    /// Opacity of the dark outline where the edge faces the light, and elsewhere.
    pub outline_lit: f32,
    pub outline: f32,
    /// Strength of the light that adjacent content casts on the edge.
    pub spill: f32,
    pub shadow: f32,
}

impl GlassTheme {
    pub(crate) fn new(appearance: Appearance) -> Self {
        let small = GlassBody {
            blur: px(2.5),
            edge_blur: px(0.8),
            saturation: 1.4,
            black: 0.156,
            white: 0.44,
            compression: 0.45,
            bevel: px(10.),
            bend: px(2.2),
            mirror: px(3.),
            mirrored: px(18.),
        };
        let large = GlassBody {
            blur: px(0.8),
            edge_blur: px(0.5),
            saturation: 1.6,
            black: 0.156,
            white: 0.6,
            compression: 0.45,
            bevel: px(16.),
            bend: px(3.6),
            mirror: px(5.),
            mirrored: px(32.),
        };
        match appearance {
            Appearance::Dark => Self {
                small,
                large,
                darken: 0.5,
                lighten: 0.,
                fill: hsla(0.6, 0.5, 0.6, 0.02),
                ground: gpui::rgb(0x2e2f33).into(),
                light: GlassLight {
                    above: 0.62,
                    below: 0.62,
                    line: 0.29,
                    glow: 0.2,
                },
                trail: GlassTrail {
                    white: 0.1,
                    tip: 0.95,
                    groove: hsla(0., 0., 1., 0.1),
                    halo: 0.23,
                    glow: 0.62,
                    lift: 1.,
                    ceiling: 0.5,
                    shade: 0.,
                },
                outline_lit: 0.,
                outline: 0.6,
                spill: 0.25,
                shadow: 0.24,
            },
            Appearance::Light => Self {
                small: GlassBody {
                    black: 0.84,
                    white: 0.985,
                    compression: 0.,
                    ..small
                },
                large: GlassBody {
                    saturation: 1.8,
                    black: 0.8,
                    white: 0.97,
                    compression: 0.,
                    ..large
                },
                darken: 0.,
                lighten: 0.35,
                fill: hsla(0.6, 0.6, 0.6, 0.015),
                ground: gpui::rgb(0xf6f7f9).into(),
                light: GlassLight {
                    above: 0.6,
                    below: 0.8,
                    line: 0.15,
                    glow: 0.6,
                },
                trail: GlassTrail {
                    white: 0.,
                    tip: 0.15,
                    groove: hsla(0., 0., 0., 0.05),
                    halo: 0.13,
                    glow: 0.36,
                    lift: 0.,
                    ceiling: 1.,
                    shade: 0.8,
                },
                outline_lit: 0.07,
                outline: 0.25,
                spill: 0.,
                shadow: 0.05,
            },
        }
    }
}

impl GlassTheme {
    /// Interpolates between two themes.
    pub(crate) fn mix(from: &Self, to: &Self, amount: f32) -> Self {
        let mix = |from: f32, to: f32| from + (to - from) * amount;
        let body = |from: &GlassBody, to: &GlassBody| GlassBody {
            saturation: mix(from.saturation, to.saturation),
            black: mix(from.black, to.black),
            white: mix(from.white, to.white),
            compression: mix(from.compression, to.compression),
            ..*to
        };
        Self {
            small: body(&from.small, &to.small),
            large: body(&from.large, &to.large),
            darken: mix(from.darken, to.darken),
            lighten: mix(from.lighten, to.lighten),
            fill: crate::theme::mix(from.fill, to.fill, amount),
            ground: crate::theme::mix(from.ground, to.ground, amount),
            light: GlassLight {
                above: mix(from.light.above, to.light.above),
                below: mix(from.light.below, to.light.below),
                line: mix(from.light.line, to.light.line),
                glow: mix(from.light.glow, to.light.glow),
            },
            trail: GlassTrail {
                white: mix(from.trail.white, to.trail.white),
                tip: mix(from.trail.tip, to.trail.tip),
                groove: crate::theme::mix(from.trail.groove, to.trail.groove, amount),
                halo: mix(from.trail.halo, to.trail.halo),
                glow: mix(from.trail.glow, to.trail.glow),
                lift: mix(from.trail.lift, to.trail.lift),
                ceiling: mix(from.trail.ceiling, to.trail.ceiling),
                shade: mix(from.trail.shade, to.trail.shade),
            },
            outline_lit: mix(from.outline_lit, to.outline_lit),
            outline: mix(from.outline, to.outline),
            spill: mix(from.spill, to.spill),
            shadow: mix(from.shadow, to.shadow),
        }
    }
}

/// A piece of glass: its body, corner radius, and how much of its own color it
/// has.
///
/// ```ignore
/// // A static bar: the glass is drawn behind the content.
/// div().relative().child(Glass::large(px(20.)).pane(cx)).child(content)
/// // Something that grows and fades: the glass and its content are one layer.
/// with_effect(content, Glass::small(px(12.)).effect(cx).scale(s).opacity(o))
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Glass {
    large: bool,
    radius: Pixels,
    backing: f32,
    tint: Option<Hsla>,
    /// Extra light on the edge, from 0 to 1.
    lift: f32,
    /// Opacity added to the shadow.
    shade: f32,
    touch: Option<Touch>,
    trail: Option<LightTrail>,
}

impl Glass {
    /// For elements about the size of a menu, or smaller.
    pub fn small(radius: Pixels) -> Self {
        Self {
            large: false,
            radius,
            backing: 0.,
            tint: None,
            lift: 0.,
            shade: 0.,
            touch: None,
            trail: None,
        }
    }

    pub(crate) fn radius(self) -> Pixels {
        self.radius
    }

    /// Makes the shadow darker, for glass on top of text. From 0 to 1.
    pub fn shaded(mut self, amount: f32) -> Self {
        self.shade = amount;
        self
    }

    /// Adds a line of light along the top edge.
    pub(crate) fn lit(mut self, trail: Option<LightTrail>) -> Self {
        self.trail = trail;
        self
    }

    /// For bars and panels that hold text.
    pub fn large(radius: Pixels) -> Self {
        Self {
            large: true,
            ..Self::small(radius)
        }
    }

    /// Makes less of the backdrop visible by mixing in the color glass has over
    /// an empty window. For content with more text than a label: 0.35 for a
    /// message, 0.7 for a dialog.
    pub fn backing(mut self, amount: f32) -> Self {
        self.backing = amount;
        self
    }

    /// Replaces the default tint, for glass on top of content with its own
    /// colors.
    pub fn tinted(mut self, tint: Hsla) -> Self {
        self.tint = Some(tint);
        self
    }

    fn material(self, theme: &Theme) -> Backdrop {
        let glass = &theme.glass;
        let body = if self.large { glass.large } else { glass.small };
        let light = 1. + 0.7 * self.lift;
        Backdrop {
            blur: body.blur,
            edge_blur: Some(body.edge_blur),
            saturation: body.saturation,
            black: body.black,
            white: body.white,
            compression: body.compression,
            surroundings: Some(Surroundings {
                blur: px(16.),
                darken: glass.darken,
                lighten: glass.lighten,
            }),
            tint: match self.tint {
                Some(tint) => tint,
                None if self.backing > 0. => glass.ground.opacity(self.backing),
                None => glass.fill,
            },
            corner_radii: Corners::all(self.radius),
            refraction: Some(Refraction {
                depth: body.bevel,
                distance: body.bend,
            }),
            mirror: Some(Mirror {
                width: body.mirror,
                depth: body.bevel,
                distance: body.mirrored,
            }),
            rim: Some(Rim {
                key_angle: Radians(0.),
                key: glass.light.above,
                fill_angle: Radians(std::f32::consts::PI),
                fill: glass.light.below,
                // Vertical edges get a little of both lights.
                spread: -0.1,
                width: px(0.75),
                glow_width: px(7.),
                glow: glass.light.glow,
                response: 0.,
                saturation: 1.,
                gain: 1.,
                lift: glass.light.line * light,
            }),
            outline: Some(Outline {
                width: px(0.5),
                opacity: glass.outline,
                lit_opacity: glass.outline_lit,
            }),
            bleed: (glass.spill > 0.).then_some(Bleed {
                distance: px(8.),
                width: px(12.),
                blur: px(6.),
                strength: glass.spill,
            }),
            shadow: Some(BackdropShadow {
                offset: point(px(0.), px(4.)),
                blur: px(7.),
                opacity: glass.shadow + self.shade,
            }),
            touch: self.touch,
            trail: self.trail,
            // Prevents banding in wide, evenly colored areas.
            noise: 0.003,
            ..Backdrop::default()
        }
    }

    /// The effect that draws this glass behind an element and composites both as
    /// one layer. Text inside gets grayscale antialiasing, so use this for
    /// elements that move, scale or fade, and [`Self::pane`] for static ones.
    pub fn effect(self, theme: &Theme) -> Effect {
        Effect::new().backdrop(self.material(theme))
    }

    /// Only the glass, filling its `relative` parent. Add it as the first child.
    pub fn pane(self, cx: &App) -> impl IntoElement + use<> {
        with_effect(div().absolute().inset_0(), self.effect(cx.theme()))
    }
}

/// The pointer state of a glass button.
struct Pressed {
    hovered: bool,
    down: bool,
    at: Point<Pixels>,
}

/// A glass capsule that acts as a button. Its edge brightens on hover, and a
/// press spreads light from the point that was pressed.
#[derive(IntoElement)]
pub struct GlassButton {
    id: gpui::ElementId,
    base: gpui::Div,
    radius: Pixels,
    held: bool,
    on_click: Option<ClickHandler>,
}

type ClickHandler = Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static>;

impl GlassButton {
    pub fn new(id: impl Into<gpui::ElementId>, radius: Pixels) -> Self {
        Self {
            id: id.into(),
            base: div(),
            radius,
            held: false,
            on_click: None,
        }
    }

    /// Keeps the hovered look while the menu or panel it opened is open.
    pub fn held(mut self, held: bool) -> Self {
        self.held = held;
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl Styled for GlassButton {
    fn style(&mut self) -> &mut gpui::StyleRefinement {
        self.base.style()
    }
}

impl ParentElement for GlassButton {
    fn extend(&mut self, elements: impl IntoIterator<Item = gpui::AnyElement>) {
        self.base.extend(elements);
    }
}

impl RenderOnce for GlassButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state: Entity<Pressed> =
            window.use_keyed_state((self.id.clone(), "press"), cx, |_, _| Pressed {
                hovered: false,
                down: false,
                at: Point::default(),
            });
        let focus = focus_of(&self.id, window, cx);
        let ring = focus_ring(&focus, self.radius, window, cx);
        let (hovered, down, at) = {
            let state = state.read(cx);
            (state.hovered || self.held, state.down, state.at)
        };
        let ease = |on: bool| if on { 1. } else { 0. };
        let lift = transition(
            (self.id.clone(), "lift"),
            ease(hovered),
            motion::fade(),
            window,
            cx,
        );
        let light = transition(
            (self.id.clone(), "light"),
            ease(down),
            motion::fade(),
            window,
            cx,
        );
        let glass = Glass {
            lift,
            touch: (light > 0.).then_some(Touch {
                position: at,
                radius: self.radius * 2.5,
                strength: 0.28 * light,
            }),
            ..Glass::small(self.radius)
        };
        let theme = cx.theme();
        let tint = theme.hover.opacity(lift);
        let (hover, press, release) = (state.clone(), state.clone(), state.clone());
        // Releasing anywhere ends the press, even over the float it opened.
        let ends = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                if !down {
                    return;
                }
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        release.update(cx, |state, cx| {
                            state.down = false;
                            cx.notify();
                        });
                    }
                });
            },
        )
        .absolute();
        // Added last, so that the glass and the tint are behind it.
        let content = self.base;
        div()
            .id(self.id)
            .relative()
            .flex_none()
            .cursor_pointer()
            .track_focus(&focus.tab_stop(true))
            .key_context(PRESSED)
            .on_hover(move |hovered, _, cx| {
                let hovered = *hovered;
                hover.update(cx, |state, cx| {
                    state.hovered = hovered;
                    cx.notify();
                });
            })
            .on_mouse_down(
                gpui::MouseButton::Left,
                move |event: &MouseDownEvent, _, cx| {
                    press.update(cx, |state, cx| {
                        (state.down, state.at) = (true, event.position);
                        cx.notify();
                    });
                },
            )
            .when_some(self.on_click, |button, on_click| button.on_click(on_click))
            .child(ends)
            .child(glass.pane(cx))
            .child(div().absolute().inset_0().rounded(self.radius).bg(tint))
            .child(content.relative())
            .children(ring)
    }
}

/// The area where a page scrolls under the capsules of the top bar. The page is
/// blurred more towards the edge of the window and fades into the window's
/// color, so there is no visible line. Place it between the page and the top
/// bar.
#[derive(IntoElement)]
pub struct ScrollEdge {
    /// Whether content has scrolled under it.
    under: bool,
    /// Whether a list header is stuck right below the top bar.
    headed: bool,
}

impl ScrollEdge {
    pub fn new(under: bool) -> Self {
        Self {
            under,
            headed: false,
        }
    }

    /// Limits the effect to the top bar and makes it stronger there, so that it
    /// does not blur a list header stuck below the bar.
    pub fn headed(mut self, headed: bool) -> Self {
        self.headed = headed;
        self
    }
}

impl RenderOnce for ScrollEdge {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let shown = transition(
            "scroll-edge",
            if self.under { 1. } else { 0. },
            motion::fade(),
            window,
            cx,
        );
        let height = px(if self.headed { TOP_BAR } else { 84. });
        let edge = div().absolute().top_0().left_0().right_0().h(height);
        if shown <= 0. {
            return edge;
        }
        // Two fixed blurs. Unless `headed` is set, the stronger one ends first.
        let blurred = |blur: f32, solid: f32, end: f32| {
            let mask = LinearMask::new(
                point(px(0.), px(0.)),
                point(px(0.), height),
                &[mask_stop(solid, 1.), mask_stop(end, 0.)],
            );
            with_effect(
                div().absolute().inset_0(),
                Effect::new()
                    .backdrop(Backdrop {
                        blur: px(blur),
                        ..Backdrop::default()
                    })
                    .mask(mask),
            )
        };
        let window_color = cx.theme().window;
        let tint = |from: f32, to: f32| {
            linear_gradient(
                180.,
                linear_color_stop(window_color.opacity(from), 0.),
                linear_color_stop(window_color.opacity(to), 1.),
            )
        };
        // Where the gradient changes slope, as a fraction of the height, and its
        // strength at the top and at that point.
        let (turn, top, middle) = if self.headed {
            (0.6, 0.72, 0.50)
        } else {
            (0.45, 0.55, 0.30)
        };
        // Rounded the same way as the height of the upper half, because a gap
        // between the halves would show the page as a line.
        let turn = window.box_length(height * turn);
        let strong = if self.headed {
            blurred(10., 0.6, 1.)
        } else {
            blurred(10., 0.15, 0.7)
        };
        edge.opacity(shown)
            .child(blurred(3., 0.25, 1.))
            .child(strong)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(turn)
                    .bg(tint(top, middle)),
            )
            .child(
                div()
                    .absolute()
                    .top(turn)
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .bg(tint(middle, 0.)),
            )
    }
}
