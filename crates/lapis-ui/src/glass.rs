//! The one material of everything that floats: the sidebar, the player bar,
//! the capsules of the top bar, menus, tooltips, messages and dialogs. Blocks
//! inside a page are not glass; they use [`Theme::ink`].
//!
//! Every number of the material is in [`GlassTheme::new`].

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

/// How a piece of glass treats what is behind it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlassBody {
    /// Standard deviation of the blur.
    pub blur: Pixels,
    /// The same at the edge.
    pub edge_blur: Pixels,
    pub saturation: f32,
    /// What black and white behind it become. The narrower the range, the
    /// better text reads on it; it follows the theme, never the backdrop.
    pub black: f32,
    pub white: f32,
    /// How much light it takes from what is light behind it, so that dark glass
    /// stays dark over a white cover. From 0 to 0.5.
    pub compression: f32,
    /// Width of the bevel, and how far it shifts what is behind the edge. Much
    /// more than a quarter of the width draws letters out.
    pub bevel: Pixels,
    pub bend: Pixels,
    /// Width of the strip along the edge that mirrors what is further inside,
    /// and from how far inside.
    pub mirror: Pixels,
    pub mirrored: Pixels,
}

/// The light on the edge of a piece of glass, from above and from below.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlassLight {
    pub above: f32,
    pub below: f32,
    /// How bright the line at the edge is, and what is left of it in the glow
    /// behind it.
    pub line: f32,
    pub glow: f32,
}

/// How the light of the progress shines into the glass of the player bar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlassTrail {
    /// How white the line is, and what it turns into at its head.
    pub white: f32,
    pub tip: f32,
    /// The part that has not been played.
    pub groove: Hsla,
    /// How bright the glow is right next to it on both sides of the edge.
    pub halo: f32,
    /// How bright the wide glow in the glass is, what it adds to what is dark
    /// up to which brightness, and how much it colours what is light.
    pub glow: f32,
    pub lift: f32,
    pub ceiling: f32,
    pub shade: f32,
}

/// What glass is made of in one appearance.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlassTheme {
    /// Capsules, menus, tooltips, messages.
    pub small: GlassBody,
    /// The sidebar and the player bar. Covers and letters passing under them
    /// stay recognisable.
    pub large: GlassBody,
    /// Darkens glass in light surroundings, and lightens it in dark ones.
    pub darken: f32,
    pub lighten: f32,
    /// Mixed into every piece that has no backing of its own.
    pub fill: Hsla,
    /// What glass looks like over the empty window, for [`Glass::backing`].
    pub ground: Hsla,
    pub light: GlassLight,
    pub trail: GlassTrail,
    /// The dark line around it, where the edge faces the light and elsewhere.
    pub outline_lit: f32,
    pub outline: f32,
    /// Light from next to it that falls on its edge.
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
    /// On the way from one to the other.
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

/// A piece of glass: which body, how round, and how much of its own colour it
/// carries.
///
/// ```ignore
/// // A bar that stays: the glass goes behind the content.
/// div().relative().child(Glass::large(px(20.)).pane(cx)).child(content)
/// // Something that grows and fades: the glass carries the content with it.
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
    /// How much darker its shadow is than that of other glass.
    shade: f32,
    touch: Option<Touch>,
    trail: Option<LightTrail>,
}

impl Glass {
    /// For what is about as large as a menu, or smaller.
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

    /// For what lies on something with text, from 0 to 1.
    pub fn shaded(mut self, amount: f32) -> Self {
        self.shade = amount;
        self
    }

    /// A line of light along its upper edge.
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

    /// Lets this much less of what is behind it show, in the colour it has over
    /// the empty window. For more text than a label: 0.35 for a message, 0.7 for
    /// a dialog.
    pub fn backing(mut self, amount: f32) -> Self {
        self.backing = amount;
        self
    }

    /// Lays this colour over it instead of the usual one, for what is on
    /// something with colours of its own.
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
                // Upright edges catch a little of both.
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
            // Keeps wide, flat blurs from banding.
            noise: 0.003,
            ..Backdrop::default()
        }
    }

    /// The effect that draws this glass behind an element and composites both
    /// as one. Text inside is antialiased in grey, so use it for what moves,
    /// scales or fades, and [`Self::pane`] for what stays.
    pub fn effect(self, theme: &Theme) -> Effect {
        Effect::new().backdrop(self.material(theme))
    }

    /// The glass alone, filling its `relative` parent. Put it first.
    pub fn pane(self, cx: &App) -> impl IntoElement + use<> {
        with_effect(div().absolute().inset_0(), self.effect(cx.theme()))
    }
}

/// Where a pressable piece of glass is in its reaction to the pointer.
struct Pressed {
    hovered: bool,
    down: bool,
    at: Point<Pixels>,
}

/// A capsule of glass that is a button: its edge brightens under the pointer,
/// and a press spreads light from where it lands.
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

    /// Draws it as hovered while what it opened is open.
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
        // A release anywhere ends the press, also over what the press opened.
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
        // Behind whatever content it was given.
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

/// Where a page slides under the capsules of the top bar: blurred more and
/// more towards the window's edge and fading into the window's colour, so
/// there is no line. Mount it between the page and the top bar.
#[derive(IntoElement)]
pub struct ScrollEdge {
    /// Whether something has scrolled under it.
    under: bool,
    /// The head of a list has stopped right below the top bar.
    headed: bool,
}

impl ScrollEdge {
    pub fn new(under: bool) -> Self {
        Self {
            under,
            headed: false,
        }
    }

    /// Ends with the top bar, stronger until there, so that it does not blur
    /// the head of a list that has stopped below it.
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
        // Two fixed blurs, the stronger one ending sooner.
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
        // Where the tint turns, as a share of the height, and how strong it is
        // at the top and there.
        let (turn, top, middle) = if self.headed {
            (0.6, 0.72, 0.50)
        } else {
            (0.45, 0.55, 0.30)
        };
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
                    .h(height * turn)
                    .bg(tint(top, middle)),
            )
            .child(
                div()
                    .absolute()
                    .top(height * turn)
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .bg(tint(middle, 0.)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How far inside a bevel that shifts the edge by `shift` shows what is at
    /// `depth`.
    fn shown(depth: f32, bevel: f32, shift: f32) -> f32 {
        let x = (depth / bevel).min(1.);
        depth + shift * (1. - ((2. - x) * x).sqrt())
    }

    #[test]
    fn letters_behind_the_edge_are_not_drawn_out() {
        let theme = GlassTheme::new(Appearance::Dark);
        for body in [theme.small, theme.large] {
            let [bevel, bend, mirror, mirrored] =
                [body.bevel, body.bend, body.mirror, body.mirrored].map(Pixels::as_f32);
            let stretch = |depth: f32, shift| {
                let step = 0.01;
                let way = shown(depth + step, bevel, shift) - shown(depth, bevel, shift);
                (step / way).abs()
            };
            for part in 1..100 {
                let part = part as f32 / 100.;
                assert!(stretch(mirror * part, mirrored) < 1.5, "{body:?}, {part}");
                // Up to there the mirror image is all there is.
                let inside = mirror * 0.6 + (bevel - mirror * 0.6) * part;
                assert!(stretch(inside, bend) < 1.5, "{body:?}, {part}");
            }
        }
    }
}
