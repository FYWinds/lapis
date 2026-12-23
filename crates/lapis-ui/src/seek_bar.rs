//! The playback progress as a plain bar, and as a line along the lower edge of
//! a small element.

use std::panic::Location;
use std::rc::Rc;
use std::sync::LazyLock;
use std::time::Duration;

use gpui::{
    App, Bounds, Corners, CustomShader, Element, ElementId, EntityId, GlobalElementId, Hitbox,
    HitboxBehavior, Hsla, InspectorElementId, IntoElement, LayoutId, Pixels, RenderOnce, Rgba,
    ShaderUniforms, SharedString, Style, Window, canvas, div, fill, point, prelude::*, px,
    relative, size,
};
use gpui_base::transition;

use crate::scrub::{Dragged, Grip, Naming, Scrub, SeekHandler, Straight, TimeTip};
use crate::{ActiveTheme, format, motion};

const HEIGHT: f32 = 16.;
/// How far the knob extends beyond the ends of the bar.
const MARGIN: f32 = 8.;

static SHADER: LazyLock<CustomShader> = LazyLock::new(|| {
    CustomShader::new(
        r#"
// params[0]: length of the bar, filled length and distance it grows per second,
// all in logical pixels, and device pixels per logical pixel; params[1]:
// strength of the hover effect; params[2..4]: colors of the groove, the filled
// part and the knob.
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

/// Thickness of a [`SeekEdge`], and the height at the edge that accepts presses.
const EDGE: f32 = 3.;
const REACH: f32 = 9.;

/// Playback position of a track.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Progress {
    pub at: Duration,
    pub length: Duration,
    /// Seconds of the track played per second. Zero while paused.
    pub speed: f32,
}

impl Progress {
    /// The position as a fraction from 0 to 1.
    pub(crate) fn fraction(&self) -> f32 {
        let length = self.length.as_secs_f32();
        if length > 0. {
            (self.at.as_secs_f32() / length).clamp(0., 1.)
        } else {
            0.
        }
    }

    /// The fraction of the track that is played per second.
    pub(crate) fn rate(&self) -> f32 {
        let length = self.length.as_secs_f32();
        if length > 0. { self.speed / length } else { 0. }
    }
}

/// A bar that advances by itself while the track plays, and seeks when the user
/// releases it.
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

    /// Draws the bar in the color of the surrounding text, for places where the
    /// background has colors of its own.
    pub fn ink(mut self, ink: Hsla) -> Self {
        self.ink = Some(ink);
        self
    }

    pub(crate) fn dragged(mut self, dragged: Dragged) -> Self {
        self.dragged = Some(dragged);
        self
    }

    /// Returns the name of a position, for the tooltip that shows its time.
    pub fn naming(mut self, naming: impl Fn(Duration) -> Option<SharedString> + 'static) -> Self {
        self.naming = Some(Rc::new(naming));
        self
    }
}

impl RenderOnce for SeekBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let grip = window.use_keyed_state(self.id.clone(), cx, |_, _| Grip::default());
        let mut grip = grip.read(cx).clone();
        if let Some(dragged) = self.dragged {
            grip.dragged = dragged;
        }
        let hot = transition(
            (self.id.clone(), "hot"),
            f32::from(grip.is_hot()),
            motion::fade(),
            window,
            cx,
        );
        SeekElement {
            id: self.id,
            ink: self.ink,
            progress: self.progress,
            hot,
            grip,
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
    grip: Grip,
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
        let (fraction, rate) = match self.grip.dragged.get() {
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
        let scrub = Scrub {
            grip: self.grip.clone(),
            view: self.view,
            tip: Some(TimeTip {
                id: self.id.clone(),
                length: self.progress.length,
                naming: self.naming.clone(),
            }),
            focus: None,
            on_seek: self.on_seek.clone(),
        };
        let tip = px(2.);
        scrub.listen(Straight { bounds, tip }, [area.clone()].into(), window);
    }
}

/// A [`SeekBar`] between the current time and the length of the track. Fills the
/// available width.
#[derive(IntoElement)]
pub struct SeekLine {
    bar: SeekBar,
    ink: Option<Hsla>,
    widest: Option<Pixels>,
}

impl SeekLine {
    pub fn new(bar: SeekBar) -> Self {
        Self {
            bar,
            ink: None,
            widest: None,
        }
    }

    /// Color of the times; defaults to that of text on glass.
    pub fn ink(mut self, color: Hsla) -> Self {
        self.ink = Some(color);
        self
    }

    /// Maximum width of the bar.
    pub fn widest(mut self, width: Pixels) -> Self {
        self.widest = Some(width);
        self
    }
}

impl RenderOnce for SeekLine {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let own = window
            .use_keyed_state((self.bar.id.clone(), "line"), cx, |_, _| Dragged::default())
            .read(cx)
            .clone();
        let dragged = self.bar.dragged.clone().unwrap_or(own);
        let progress = self.bar.progress;
        let at = dragged
            .get()
            .map_or(progress.at, |fraction| progress.length.mul_f32(fraction));
        let theme = cx.theme();
        let ink = self.ink.unwrap_or(theme.text_on_glass);
        let time = |time: Duration| {
            div()
                .flex_none()
                .min_w(px(28.))
                .text_size(theme.text_caption)
                .text_color(ink)
                .font_features(format::tabular())
                .child(format::clock(time))
        };
        div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(time(at))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when_some(self.widest, |bar, widest| bar.max_w(widest))
                    .child(self.bar.dragged(dragged)),
            )
            .child(time(progress.length).flex().justify_end())
    }
}

/// The progress along the lower edge of an element with rounded corners, which
/// it follows. Add it as the last child of that element, which has to be
/// `relative`. There is no room to show the time.
#[derive(IntoElement)]
pub struct SeekEdge {
    bar: SeekBar,
    radius: Pixels,
}

impl SeekEdge {
    pub fn new(bar: SeekBar, radius: Pixels) -> Self {
        Self { bar, radius }
    }
}

impl RenderOnce for SeekEdge {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let SeekBar {
            id,
            progress,
            ink,
            dragged,
            on_seek,
            ..
        } = self.bar;
        let grip = window.use_keyed_state(id, cx, |_, _| Grip::default());
        let mut grip = grip.read(cx).clone();
        if let Some(dragged) = dragged {
            grip.dragged = dragged;
        }
        let scrub = Scrub {
            grip: grip.clone(),
            view: window.current_view(),
            tip: None,
            focus: None,
            on_seek,
        };
        let theme = cx.theme();
        let (groove, done) = (theme.track, ink.unwrap_or(theme.accent));
        let radius = self.radius;
        canvas(
            |bounds, window, _| {
                let mut area = bounds;
                area.origin.y = bounds.bottom() - px(REACH);
                area.size.height = px(REACH);
                window.insert_hitbox(area, HitboxBehavior::BlockMouseExceptScroll)
            },
            move |bounds, area: Hitbox, window, _| {
                let fraction = grip.dragged.get().unwrap_or(progress.fraction());
                // Only the lowest part of the whole shape is visible.
                let part = |width: Pixels| {
                    let height = px(EDGE);
                    let mut part = bounds;
                    part.origin.y = bounds.bottom() - height;
                    part.size = size(width, height);
                    gpui::ContentMask { bounds: part }
                };
                let shape = |color: Hsla| fill(bounds, color).corner_radii(radius);
                for (width, color) in [
                    (bounds.size.width, groove),
                    (bounds.size.width * fraction, done),
                ] {
                    window.with_content_mask(Some(part(width)), |window| {
                        window.paint_quad(shape(color));
                    });
                }
                let tip = px(0.);
                scrub.listen(Straight { bounds, tip }, [area].into(), window);
            },
        )
        .absolute()
        .inset_0()
    }
}
