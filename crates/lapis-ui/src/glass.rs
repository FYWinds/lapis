//! The one material of everything that floats: the sidebar, the player bar,
//! the capsules of the top bar, menus, tooltips, messages and dialogs. Blocks
//! inside a page are not glass; they use [`Theme::ink`].
//!
//! Every number of the material is in [`GlassTheme::new`].

use gpui::{
    App, Backdrop, BackdropShadow, Corners, DispatchPhase, Effect, Entity, Fresnel, Glare, Hsla,
    IntoElement, LinearMask, MouseDownEvent, MouseUpEvent, Pixels, Point, Radians, Refraction,
    RenderOnce, Touch, Window, canvas, div, hsla, linear_color_stop, linear_gradient, mask_stop,
    point, prelude::*, px, with_effect,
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
    pub saturation: f32,
    /// What black and white behind it become. The narrower the range, the
    /// better text reads on it; it follows the theme, never the backdrop.
    pub black: f32,
    pub white: f32,
    /// How far the bevel shifts what is behind the edge.
    pub bend: Pixels,
}

/// What glass is made of in one appearance.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlassTheme {
    /// Capsules, menus, tooltips, messages.
    pub small: GlassBody,
    /// The sidebar and the player bar. Thicker: a softer blur, and a wider
    /// range with more colour, so covers passing under it stay recognisable.
    pub large: GlassBody,
    /// Mixed into every piece that has no backing of its own.
    pub fill: Hsla,
    /// The window's colour, for [`Glass::backing`].
    pub window: Hsla,
    /// The even light along the edge.
    pub rim: f32,
    /// The highlight at the top right and bottom left corners.
    pub glint: f32,
    /// How far in from the edge both reach.
    pub edge_width: Pixels,
    pub shadow: f32,
}

impl GlassTheme {
    pub(crate) fn new(appearance: Appearance, window: Hsla) -> Self {
        let (small, large, rim, glint) = match appearance {
            Appearance::Dark => ((0.10, 0.30), (0.08, 0.38), 0.09, 0.42),
            Appearance::Light => ((0.76, 1.00), (0.62, 1.00), 0.10, 0.45),
        };
        Self {
            small: GlassBody {
                blur: px(6.),
                saturation: 1.,
                black: small.0,
                white: small.1,
                bend: px(40.),
            },
            large: GlassBody {
                blur: px(8.),
                saturation: 1.4,
                black: large.0,
                white: large.1,
                bend: px(30.),
            },
            fill: hsla(0., 0., 1., 0.02),
            window,
            rim,
            glint,
            edge_width: px(16.),
            shadow: 0.10,
        }
    }
}

impl GlassTheme {
    /// On the way from one to the other.
    pub(crate) fn mix(from: &Self, to: &Self, amount: f32) -> Self {
        let mix = |from: f32, to: f32| from + (to - from) * amount;
        let body = |from: &GlassBody, to: &GlassBody| GlassBody {
            black: mix(from.black, to.black),
            white: mix(from.white, to.white),
            ..*to
        };
        Self {
            small: body(&from.small, &to.small),
            large: body(&from.large, &to.large),
            rim: mix(from.rim, to.rim),
            glint: mix(from.glint, to.glint),
            ..*to
        }
    }
}

/// A piece of glass: which body, how round, and how much of the window's
/// colour it carries.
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

    /// For bars and panels that hold text.
    pub fn large(radius: Pixels) -> Self {
        Self {
            large: true,
            ..Self::small(radius)
        }
    }

    /// Mixes in this much of the window's colour. For more text than a label:
    /// 0.35 for a message, 0.7 for a dialog.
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
            edge_blur: Some(px(0.5)),
            saturation: body.saturation,
            black: body.black,
            white: body.white,
            tint: match self.tint {
                Some(tint) => tint,
                None if self.backing > 0. => glass.window.opacity(self.backing),
                None => glass.fill,
            },
            corner_radii: Corners::all(self.radius),
            refraction: Some(Refraction {
                thickness: px(14.).min(self.radius),
                distance: body.bend,
                index: 1.4,
                dispersion: 0.04,
            }),
            fresnel: Some(Fresnel {
                range: glass.edge_width,
                hardness: 0.2,
                factor: glass.rim * light,
            }),
            glare: Some(Glare {
                angle: Radians(std::f32::consts::FRAC_PI_4),
                factor: glass.glint * light,
                range: glass.edge_width,
                hardness: 0.2,
                convergence: 0.5,
                opposite: 0.8,
            }),
            shadow: Some(BackdropShadow {
                offset: point(px(0.), px(8.)),
                expand: px(18.),
                opacity: glass.shadow + self.shade,
            }),
            touch: self.touch,
            // Keeps wide, flat blurs from banding.
            noise: 0.006,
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
