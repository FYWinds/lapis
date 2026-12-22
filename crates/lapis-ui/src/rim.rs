//! The progress of what plays, as light running along the rim of the player
//! bar: from its left corner along the top edge and round the right corner.
//! Pointing at the rim brings out a handle; a click or a drag along it seeks.

use std::cell::Cell;
use std::f32::consts::{FRAC_PI_2, PI};
use std::panic::Location;
use std::rc::Rc;
use std::sync::LazyLock;

use gpui::{
    App, Bounds, Corners, CursorStyle, CustomShader, DispatchPhase, Element, ElementId, EntityId,
    GlobalElementId, Hitbox, HitboxBehavior, InspectorElementId, IntoElement, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Position, RenderOnce,
    Rgba, ShaderUniforms, Style, Window, point, px, size,
};
use gpui_base::transition;

use crate::seek_bar::{Dragged, Naming, Progress, time_tip};
use crate::{ActiveTheme, floating, motion};

/// The shader draws this far beyond the bar, for the glow.
const MARGIN: f32 = 12.;
/// The line runs along the middle of the glass's lit edge.
const INSET: f32 = 0.75;
/// This far to either side of the line the pointer takes hold of it.
const REACH: f32 = 9.;

static SHADER: LazyLock<CustomShader> = LazyLock::new(|| {
    CustomShader::new(
        r#"
// params[0]: left, top and right end of the line and its corner radius, in
// logical pixels; params[1]: how far the light has got along the line, how
// much the pointer is at it (0..1), device pixels per logical pixel, opacity;
// params[2]: the light's colour; params[3]: its head's colour; params[4]: the
// pointer's place along the line, how visible its mark is, and how far the light
// goes on in a second.

static const float RIM_PI = 3.14159265;

float rim_quarter() { return RIM_PI * params[0].w * 0.5; }

float2 rim_point(float s) {
    float r = params[0].w, q = rim_quarter();
    float top = params[0].z - params[0].x - 2.0 * r;
    if (s < q) {
        float a = RIM_PI + s / r;
        return float2(params[0].x + r + r * cos(a), params[0].y + r + r * sin(a));
    }
    if (s < q + top) return float2(params[0].x + r + s - q, params[0].y);
    float a = -RIM_PI * 0.5 + (s - q - top) / r;
    return float2(params[0].z - r + r * cos(a), params[0].y + r + r * sin(a));
}

// Distance to the line up to `head` along it.
float rim_distance(float2 p, float head) {
    float r = params[0].w, q = rim_quarter();
    float top = params[0].z - params[0].x - 2.0 * r;
    float s, d;
    if (p.x < params[0].x + r) {
        float2 v = p - float2(params[0].x + r, params[0].y + r);
        s = v.y >= 0.0 ? -1.0 : (atan2(v.y, v.x) + RIM_PI) * r;
        d = abs(length(v) - r);
    } else if (p.x > params[0].z - r) {
        float2 v = p - float2(params[0].z - r, params[0].y + r);
        s = v.y >= 0.0 ? 2.0 * q + top + 1.0 : q + top + (atan2(v.y, v.x) + RIM_PI * 0.5) * r;
        d = abs(length(v) - r);
    } else {
        s = q + p.x - params[0].x - r;
        d = abs(p.y - params[0].y);
    }
    if (s < 0.0) return distance(p, rim_point(0.0));
    if (s > head) return distance(p, rim_point(head));
    return d;
}

// How much of a line `half_width` wide to each side is left after a blur.
float rim_blurred(float d, float half_width, float sigma) {
    float k = 1.2 / (sigma * 1.41421356);
    return 0.5 * (tanh((half_width - d) * k) + tanh((half_width + d) * k));
}

float rim_disc(float2 p, float2 center, float radius, float pixel) {
    return saturate((radius - distance(p, center)) / pixel + 0.5);
}

void rim_over(inout float4 under, float3 color, float alpha) {
    under.rgb = color * alpha + under.rgb * (1.0 - alpha);
    under.a = alpha + under.a * (1.0 - alpha);
}

float4 shade(ShaderInput input) {
    float pixel = 1.0 / params[1].z;
    float2 p = input.position.xy * pixel;
    float total = 2.0 * rim_quarter() + params[0].z - params[0].x - 2.0 * params[0].w;
    float head = min(params[1].x + params[4].z * input.time, total), hot = params[1].y;
    float2 end = rim_point(head);
    float d = rim_distance(p, head);

    // The light brightens towards its head.
    float span = max(end.x, params[0].x + 60.0) - params[0].x;
    float t = saturate((p.x - params[0].x) / span);
    float late = saturate((t - 0.7) / 0.3);
    float3 color = lerp(params[2].rgb, params[3].rgb, late);
    float strength = t < 0.7 ? lerp(0.25, 0.8, t / 0.7) : lerp(0.8, 1.0, late);

    float4 result = 0.0;
    float lit = head > 0.0 ? 1.0 : 0.0;
    float glow = rim_blurred(d, lerp(3.0, 4.5, hot), 3.0) * lerp(0.7, 0.9, hot);
    rim_over(result, color, glow * strength * lit);
    float core = saturate((lerp(0.75, 1.1, hot) - d) / pixel + 0.5);
    rim_over(result, color, core * strength * lit);

    float at_head = distance(p, end);
    rim_over(result, params[2].rgb, 0.6 * exp(-at_head * at_head / 14.0) * (1.0 - hot));
    rim_over(result, params[3].rgb, rim_disc(p, end, 1.8, pixel) * (1.0 - hot));
    if (params[4].y > 0.0) {
        rim_over(result, params[3].rgb, rim_disc(p, rim_point(params[4].x), 3.0, pixel) * params[4].y * hot);
    }
    float outside = max(at_head - 5.5, 0.0);
    rim_over(result, params[2].rgb, 0.7 * exp(-outside * outside / 18.0) * hot);
    rim_over(result, 1.0, rim_disc(p, end, 5.5, pixel) * hot);

    result.a = max(result.a, 0.0001);
    return float4(result.rgb / result.a, result.a * params[1].w);
}
"#,
    )
});

/// Compiles the shader of this module before the first frame needs it.
pub fn prepare(window: &Window, cx: &App) {
    window.prepare_shader(&SHADER, cx);
}

/// The line along the rim of a bar at the origin, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Line {
    left: f32,
    top: f32,
    right: f32,
    radius: f32,
}

impl Line {
    fn new(width: f32, corner: f32) -> Self {
        Self {
            left: INSET,
            top: INSET,
            right: width - INSET,
            radius: corner - INSET,
        }
    }

    fn quarter(self) -> f32 {
        PI * self.radius / 2.
    }

    fn straight(self) -> f32 {
        self.right - self.left - 2. * self.radius
    }

    fn length(self) -> f32 {
        2. * self.quarter() + self.straight()
    }

    /// The point this far along.
    fn at(self, along: f32) -> (f32, f32) {
        let (r, quarter) = (self.radius, self.quarter());
        let around = |x: f32, angle: f32| (x + r * angle.cos(), self.top + r + r * angle.sin());
        if along < quarter {
            around(self.left + r, PI + along / r)
        } else if along < quarter + self.straight() {
            (self.left + r + along - quarter, self.top)
        } else {
            let rest = along - quarter - self.straight();
            around(self.right - r, -FRAC_PI_2 + rest / r)
        }
    }

    /// How far along the point of the line nearest to a pointer is.
    fn project(self, x: f32, y: f32) -> f32 {
        let (r, quarter) = (self.radius, self.quarter());
        let low = y - self.top - r;
        if x < self.left + r {
            if low >= 0. {
                return 0.;
            }
            let angle = low.atan2(x - self.left - r) + PI;
            (angle * r).clamp(0., quarter)
        } else if x > self.right - r {
            if low >= 0. {
                return self.length();
            }
            let angle = low.atan2(x - self.right + r) + FRAC_PI_2;
            quarter + self.straight() + (angle * r).clamp(0., quarter)
        } else {
            quarter + x - self.left - r
        }
    }

    /// Whether a pointer is close enough to take hold of the line.
    fn is_near(self, x: f32, y: f32) -> bool {
        let (px, py) = self.at(self.project(x, y));
        (x - px).hypot(y - py) <= REACH
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Pointer {
    /// Where along the line the pointer is, while it is at it.
    at: Option<f32>,
}

type SeekHandler = Rc<dyn Fn(f32, &mut Window, &mut App)>;

/// Mount it in the `relative` player bar, which it covers without catching
/// anything but what happens at the rim.
#[derive(IntoElement)]
pub struct ProgressRim {
    id: ElementId,
    progress: Progress,
    dragged: Dragged,
    corner: Pixels,
    opacity: f32,
    naming: Option<Naming>,
    on_seek: SeekHandler,
}

impl ProgressRim {
    /// `on_seek` is called once, when the user lets go.
    pub fn new(
        id: impl Into<ElementId>,
        progress: Progress,
        dragged: Dragged,
        corner: Pixels,
        on_seek: impl Fn(f32, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            progress,
            dragged,
            corner,
            opacity: 1.,
            naming: None,
            on_seek: Rc::new(on_seek),
        }
    }

    pub fn opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity;
        self
    }

    pub fn naming(mut self, naming: Option<Naming>) -> Self {
        self.naming = naming;
        self
    }
}

impl RenderOnce for ProgressRim {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let pointer = window
            .use_keyed_state(self.id.clone(), cx, |_, _| {
                Rc::new(Cell::new(Pointer::default()))
            })
            .read(cx)
            .clone();
        let now = pointer.get();
        let hot = transition(
            (self.id.clone(), "hot"),
            if now.at.is_some() || self.dragged.get().is_some() {
                1.
            } else {
                0.
            },
            motion::fade(),
            window,
            cx,
        );
        let theme = cx.theme();
        let white = |amount: f32| -> [f32; 4] {
            let Rgba { r, g, b, .. } = theme.accent.into();
            let mix = |value: f32| value + (1. - value) * amount;
            [mix(r), mix(g), mix(b), 1.]
        };
        let (light, head) = if theme.is_dark() {
            (white(0.15), white(0.65))
        } else {
            (white(0.), white(0.2))
        };
        RimElement {
            id: self.id,
            progress: self.progress,
            dragged: self.dragged,
            opacity: self.opacity,
            naming: self.naming,
            corner: self.corner.as_f32(),
            hot,
            light,
            head,
            pointer,
            view: window.current_view(),
            on_seek: self.on_seek,
        }
    }
}

struct RimElement {
    id: ElementId,
    progress: Progress,
    dragged: Dragged,
    opacity: f32,
    naming: Option<Naming>,
    corner: f32,
    hot: f32,
    light: [f32; 4],
    head: [f32; 4],
    pointer: Rc<Cell<Pointer>>,
    view: EntityId,
    on_seek: SeekHandler,
}

/// Where the pointer is along the line of a bar, and whether it is at it.
#[derive(Clone, Copy)]
struct Rim {
    line: Line,
    origin: Point<Pixels>,
}

impl Rim {
    fn local(self, position: Point<Pixels>) -> (f32, f32) {
        let local = position - self.origin;
        (local.x.as_f32(), local.y.as_f32())
    }

    fn fraction(self, position: Point<Pixels>) -> f32 {
        let (x, y) = self.local(position);
        self.line.project(x, y) / self.line.length()
    }

    fn is_near(self, position: Point<Pixels>) -> bool {
        let (x, y) = self.local(position);
        self.line.is_near(x, y)
    }

    fn point(self, fraction: f32) -> Point<Pixels> {
        let (x, y) = self.line.at(fraction * self.line.length());
        self.origin + point(px(x), px(y))
    }
}

impl Element for RimElement {
    type RequestLayoutState = ();
    type PrepaintState = Vec<Hitbox>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style {
            position: Position::Absolute,
            ..Style::default()
        };
        style.inset = gpui::Edges::all(px(0.).into());
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        window: &mut Window,
        _cx: &mut App,
    ) -> Vec<Hitbox> {
        // Half of the reach lies over the page: what is there must not react
        // to the pointer, but still scrolls.
        let reach = px(REACH);
        let corner = px(self.corner);
        let top = Bounds::new(
            bounds.origin - point(px(0.), reach),
            size(bounds.size.width, reach * 2.),
        );
        let side =
            |x: Pixels| Bounds::new(point(x - reach, bounds.top()), size(reach * 2., corner));
        [top, side(bounds.left()), side(bounds.right())]
            .map(|area| window.insert_hitbox(area, HitboxBehavior::BlockMouseExceptScroll))
            .into()
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        areas: &mut Vec<Hitbox>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let line = Line::new(bounds.size.width.as_f32(), self.corner);
        let rim = Rim {
            line,
            origin: bounds.origin,
        };
        let mut params = [[0.; 4]; gpui::SHADER_PARAMS];
        params[0] = [
            line.left + MARGIN,
            line.top + MARGIN,
            line.right + MARGIN,
            line.radius,
        ];
        let drag = self.dragged.get();
        let (fraction, rate) = match drag {
            Some(fraction) => (fraction, 0.),
            None => (self.progress.fraction(), self.progress.rate()),
        };
        params[1] = [
            fraction * line.length(),
            self.hot,
            window.scale_factor(),
            self.opacity,
        ];
        params[2] = self.light;
        params[3] = self.head;
        let pointer = self.pointer.get();
        if let (Some(at), None) = (pointer.at, drag) {
            params[4] = [at * line.length(), 0.6, 0., 0.];
        }
        params[4][2] = rate * line.length();
        let uniforms = ShaderUniforms {
            params,
            time: 0.,
            time_rate: if rate > 0. { 1. } else { 0. },
        };
        // Only the strip the light can reach, not the whole bar.
        let drawn = Bounds::new(
            bounds.origin - point(px(MARGIN), px(MARGIN)),
            size(
                bounds.size.width + px(2. * MARGIN),
                px(self.corner + 2. * MARGIN + 4.),
            ),
        );
        window.paint_shader(drawn, Corners::default(), &SHADER, uniforms, cx);

        for area in areas.iter() {
            window.set_cursor_style(CursorStyle::PointingHand, area);
        }

        let areas: Rc<[Hitbox]> = areas.drain(..).collect();
        let (state, dragged, view, id, length, naming) = (
            self.pointer.clone(),
            self.dragged.clone(),
            self.view,
            self.id.clone(),
            self.progress.length,
            self.naming.clone(),
        );
        let say = Rc::new(move |fraction: f32, window: &mut Window, cx: &mut App| {
            let text = time_tip(length.mul_f32(fraction), naming.as_ref());
            let at = rim.point(fraction) - point(px(0.), px(4.));
            floating::point_tip(&id, at, text, window, cx);
        });
        {
            let (state, dragged) = (state.clone(), dragged.clone());
            let (say, areas) = (say.clone(), areas.clone());
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let before = (state.get(), dragged.get());
                let mut now = before.0;
                let fraction = rim.fraction(event.position);
                if before.1.is_some() {
                    dragged.set(Some(fraction));
                } else {
                    let near = rim.is_near(event.position)
                        && areas.iter().any(|area| area.is_hovered(window));
                    now.at = near.then_some(fraction);
                }
                if (now, dragged.get()) == before {
                    return;
                }
                state.set(now);
                match dragged.get().or(now.at) {
                    Some(fraction) => say(fraction, window, cx),
                    None => floating::hide_tip(window, cx),
                }
                cx.notify(view);
            });
        }
        {
            let (state, dragged, say) = (state.clone(), dragged.clone(), say.clone());
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble
                    && event.button == MouseButton::Left
                    && rim.is_near(event.position)
                    && areas.iter().any(|area| area.is_hovered(window))
                {
                    let fraction = rim.fraction(event.position);
                    state.set(Pointer { at: Some(fraction) });
                    dragged.set(Some(fraction));
                    say(fraction, window, cx);
                    cx.stop_propagation();
                    cx.notify(view);
                }
            });
        }
        let on_seek = self.on_seek.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture || event.button != MouseButton::Left {
                return;
            }
            let Some(fraction) = dragged.take() else {
                return;
            };
            let near = rim.is_near(event.position);
            state.set(Pointer {
                at: near.then_some(fraction),
            });
            if !near {
                floating::hide_tip(window, cx);
            }
            on_seek(fraction, window, cx);
            cx.notify(view);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A player bar 1164 wide with corners of 20.
    fn line() -> Line {
        Line::new(1164., 20.)
    }

    #[test]
    fn a_point_of_the_line_projects_onto_itself() {
        let line = line();
        for part in 0..=40 {
            let along = line.length() * part as f32 / 40.;
            let (x, y) = line.at(along);
            assert!((line.project(x, y) - along).abs() < 0.05, "{along}");
        }
    }

    #[test]
    fn the_line_starts_and_ends_where_the_corners_do() {
        let line = line();
        let (start, end) = (line.at(0.), line.at(line.length()));
        assert!((start.0 - INSET).abs() < 1e-3 && (start.1 - 20.).abs() < 1e-3);
        assert!((end.0 - (1164. - INSET)).abs() < 1e-3 && (end.1 - 20.).abs() < 1e-3);
    }

    #[test]
    fn below_the_corners_the_pointer_holds_on_to_the_ends() {
        let line = line();
        assert_eq!(line.project(2., 50.), 0.);
        assert_eq!(line.project(1162., 50.), line.length());
        // But it does not take hold of them from there.
        assert!(!line.is_near(2., 50.));
        assert!(line.is_near(600., -6.) && !line.is_near(600., 12.));
    }
}
