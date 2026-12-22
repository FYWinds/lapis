//! The progress of what plays as a plain bar, for where there is room for one.

use std::cell::Cell;
use std::panic::Location;
use std::rc::Rc;
use std::sync::LazyLock;
use std::time::Duration;

use gpui::{
    App, Bounds, Corners, CursorStyle, CustomShader, DispatchPhase, Element, ElementId, EntityId,
    GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId, IntoElement, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, RenderOnce, Rgba,
    ShaderUniforms, SharedString, Style, Window, point, px, relative, size,
};
use gpui_base::transition;

use crate::{ActiveTheme, floating, format, motion};

const HEIGHT: f32 = 16.;
/// The knob reaches this far beyond the ends.
const MARGIN: f32 = 8.;

static SHADER: LazyLock<CustomShader> = LazyLock::new(|| {
    CustomShader::new(
        r#"
// params[0]: length of the bar, how far it is filled, how far that moves in a
// second, all in logical pixels, and device pixels per logical pixel;
// params[1]: how much the pointer is at it; params[2..4]: colours of the
// groove, the filled part and the knob.
float seek_box(float2 p, float2 from, float2 to, float pixel) {
    float2 half_size = max((to - from) * 0.5, 0.0);
    float r = min(half_size.x, half_size.y);
    float2 q = abs(p - (from + to) * 0.5) - half_size + r;
    float d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
    return saturate(0.5 - d / pixel);
}

void seek_over(inout float4 under, float4 color, float alpha) {
    alpha *= color.a;
    under.rgb = color.rgb * alpha + under.rgb * (1.0 - alpha);
    under.a = alpha + under.a * (1.0 - alpha);
}

float4 shade(ShaderInput input) {
    float pixel = 1.0 / params[0].w, hot = params[1].x;
    float2 p = input.position.xy * pixel - float2(8.0, 8.0);
    float width = params[0].x;
    float at = clamp(params[0].y + params[0].z * input.time, 0.0, width);
    float thick = lerp(2.0, 3.0, hot);
    float4 result = 0.0;
    seek_over(result, params[2], seek_box(p, float2(0.0, -thick), float2(width, thick), pixel));
    if (at > 0.0) {
        float filled = seek_box(p, float2(0.0, -thick), float2(max(at, 2.0 * thick), thick), pixel);
        seek_over(result, params[3], filled * (p.x < at ? 1.0 : 0.0));
    }
    float away = distance(p, float2(at, 0.0));
    float shadow = max(distance(p, float2(at, 1.0)) - 5.0, 0.0);
    seek_over(result, float4(0.0, 0.0, 0.0, 0.35), exp(-shadow * shadow / 4.0) * hot);
    seek_over(result, params[4], saturate((6.0 - away) / pixel + 0.5) * hot);
    result.a = max(result.a, 0.0001);
    return float4(result.rgb / result.a, result.a);
}
"#,
    )
});

/// Compiles the shader of this module before the first frame needs it.
pub fn prepare(window: &Window, cx: &App) {
    window.prepare_shader(&SHADER, cx);
}

type SeekHandler = Rc<dyn Fn(f32, &mut Window, &mut App)>;

/// Where a track is.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Progress {
    pub at: Duration,
    pub length: Duration,
    /// Seconds of the track in a second. Zero while it stands still.
    pub speed: f32,
}

impl Progress {
    /// From 0 to 1.
    pub(crate) fn fraction(&self) -> f32 {
        let length = self.length.as_secs_f32();
        if length > 0. {
            (self.at.as_secs_f32() / length).clamp(0., 1.)
        } else {
            0.
        }
    }

    /// How much of the whole passes in a second.
    pub(crate) fn rate(&self) -> f32 {
        let length = self.length.as_secs_f32();
        if length > 0. { self.speed / length } else { 0. }
    }
}

/// Where it is dragged to, from 0 to 1, by whatever shows the same progress.
pub(crate) type Dragged = Rc<Cell<Option<f32>>>;

/// What a moment of the track is called, for the tip that says its time.
pub(crate) type Naming = Rc<dyn Fn(Duration) -> Option<SharedString>>;

pub(crate) fn time_tip(at: Duration, naming: Option<&Naming>) -> SharedString {
    match naming.and_then(|naming| naming(at)) {
        Some(name) => format!("{}  {name}", format::clock(at)).into(),
        None => format::clock(at).into(),
    }
}

/// A bar that moves on by itself while the track plays, and seeks once it is
/// let go.
#[derive(IntoElement)]
pub struct SeekBar {
    id: ElementId,
    progress: Progress,
    dragged: Option<Dragged>,
    ink: Option<Hsla>,
    naming: Option<Naming>,
    on_seek: SeekHandler,
}

impl SeekBar {
    pub fn new(
        id: impl Into<ElementId>,
        progress: Progress,
        on_seek: impl Fn(f32, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            progress,
            dragged: None,
            ink: None,
            naming: None,
            on_seek: Rc::new(on_seek),
        }
    }

    /// What is behind has colours of its own: the bar is drawn in the ink of the
    /// text on it.
    pub fn ink(mut self, ink: Hsla) -> Self {
        self.ink = Some(ink);
        self
    }

    pub(crate) fn dragged(mut self, dragged: Dragged) -> Self {
        self.dragged = Some(dragged);
        self
    }

    /// What a moment is called, for the tip that says its time.
    pub fn naming(mut self, naming: impl Fn(Duration) -> Option<SharedString> + 'static) -> Self {
        self.naming = Some(Rc::new(naming));
        self
    }
}

impl RenderOnce for SeekBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (near, own) = window
            .use_keyed_state(self.id.clone(), cx, |_, _| {
                (Rc::new(Cell::new(false)), Dragged::default())
            })
            .read(cx)
            .clone();
        let dragged = self.dragged.unwrap_or(own);
        let drag = dragged.get();
        let hot = transition(
            (self.id.clone(), "hot"),
            if near.get() || drag.is_some() { 1. } else { 0. },
            motion::fade(),
            window,
            cx,
        );
        SeekElement {
            id: self.id,
            ink: self.ink,
            progress: self.progress,
            hot,
            near,
            dragged,
            naming: self.naming,
            view: window.current_view(),
            on_seek: self.on_seek,
        }
    }
}

struct SeekElement {
    id: ElementId,
    ink: Option<Hsla>,
    progress: Progress,
    hot: f32,
    near: Rc<Cell<bool>>,
    dragged: Dragged,
    naming: Option<Naming>,
    view: EntityId,
    on_seek: SeekHandler,
}

impl Element for SeekElement {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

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
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = px(HEIGHT).into();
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
    ) -> Hitbox {
        window.insert_hitbox(bounds, HitboxBehavior::BlockMouseExceptScroll)
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        area: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        let width = bounds.size.width.as_f32();
        let drag = self.dragged.get();
        let (fraction, rate) = match drag {
            Some(fraction) => (fraction, 0.),
            None => (self.progress.fraction(), self.progress.rate()),
        };
        let theme = cx.theme();
        let color = |color: gpui::Hsla| -> [f32; 4] {
            let Rgba { r, g, b, a } = color.into();
            [r, g, b, a]
        };
        let mut params = [[0.; 4]; gpui::SHADER_PARAMS];
        params[0] = [width, fraction * width, rate * width, window.scale_factor()];
        params[1][0] = self.hot;
        let (track, filled, thumb) = match self.ink {
            Some(ink) => (ink.opacity(0.18), ink, ink),
            None => (theme.track, theme.accent, theme.thumb),
        };
        params[2] = color(track);
        params[3] = color(filled);
        params[4] = color(thumb);
        let uniforms = ShaderUniforms {
            params,
            time: 0.,
            time_rate: if rate > 0. { 1. } else { 0. },
        };
        let drawn = Bounds::new(
            bounds.origin - point(px(MARGIN), px(0.)),
            size(bounds.size.width + px(2. * MARGIN), bounds.size.height),
        );
        window.paint_shader(drawn, Corners::default(), &SHADER, uniforms, cx);
        window.set_cursor_style(CursorStyle::PointingHand, area);

        let place = move |position: Point<Pixels>| {
            ((position.x - bounds.left()).as_f32() / width.max(1.)).clamp(0., 1.)
        };
        let (id, length) = (self.id.clone(), self.progress.length);
        let naming = self.naming.clone();
        let say = Rc::new(move |fraction: f32, window: &mut Window, cx: &mut App| {
            let at = point(
                bounds.left() + bounds.size.width * fraction,
                bounds.top() + px(2.),
            );
            let text = time_tip(length.mul_f32(fraction), naming.as_ref());
            floating::point_tip(&id, at, text, window, cx);
        });
        let (near, dragged, view) = (self.near.clone(), self.dragged.clone(), self.view);
        {
            let (near, dragged, say, area) =
                (near.clone(), dragged.clone(), say.clone(), area.clone());
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let is_near = area.is_hovered(window);
                let was_near = near.replace(is_near);
                if dragged.get().is_some() {
                    dragged.set(Some(place(event.position)));
                } else if !is_near && !was_near {
                    return;
                }
                if is_near || dragged.get().is_some() {
                    say(place(event.position), window, cx);
                } else {
                    floating::hide_tip(window, cx);
                }
                cx.notify(view);
            });
        }
        {
            let (dragged, area) = (dragged.clone(), area.clone());
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble
                    && event.button == MouseButton::Left
                    && area.is_hovered(window)
                {
                    let fraction = place(event.position);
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
            if let Some(fraction) = dragged.take() {
                if !near.get() {
                    floating::hide_tip(window, cx);
                }
                on_seek(fraction, window, cx);
                cx.notify(view);
            }
        });
    }
}
