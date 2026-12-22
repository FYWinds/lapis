//! The colours of a cover, flowing: what is behind the page that is all lyrics.

use std::sync::LazyLock;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, Corners, CustomShader, Effect, IntoElement, Pixels, RenderOnce, ShaderUniforms,
    Window, canvas, prelude::*, px, relative, with_effect,
};
use gpui_base::Easing;

use crate::palette::{MESH, MESH_ROWS, Palette, Rgb, Tone, distance};
use crate::{ActiveTheme, Appearance, Coast, motion};

/// How long the colours take to those of the next cover.
const FOLLOW: Duration = Duration::from_millis(1200);
/// It has come to rest about a second and a half after the music.
const REST: f32 = 1.8;

/// What both have in common: noise, and the darker bands above and below, on
/// which the controls stand.
macro_rules! flow_shader {
    ($body:literal) => {
        LazyLock::new(|| {
            CustomShader::new(concat!(
                r#"
float flow_hash(float2 p) {
    p = frac(p * float2(123.34, 456.21));
    p += dot(p, p + 45.32);
    return frac(p.x * p.y);
}

float flow_noise(float2 p) {
    float2 i = floor(p), f = frac(p);
    float2 u = f * f * (3.0 - 2.0 * f);
    return lerp(
        lerp(flow_hash(i), flow_hash(i + float2(1.0, 0.0)), u.x),
        lerp(flow_hash(i + float2(0.0, 1.0)), flow_hash(i + float2(1.0, 1.0)), u.x), u.y);
}

// Also with the edges the wrong way round.
float flow_smooth(float from, float to, float x) {
    float t = saturate((x - from) / (to - from));
    return t * t * (3.0 - 2.0 * t);
}

float4 flow_finish(ShaderInput input, float3 color, float3 edge, float2 band) {
    float y = input.uv.y;
    float e = flow_smooth(band.x * 2.4, 0.0, y) * 0.5 + flow_smooth(1.0 - band.y * 2.0, 1.0, y) * 0.72;
    color = lerp(color, edge, clamp(e, 0.0, 0.85));
    color += (flow_hash(input.position + frac(input.time * 3.1) * 91.0) - 0.5) * (2.0 / 255.0);
    return float4(color, 1.0);
}
"#,
                $body
            ))
        })
    };
}

static CLOUDS: LazyLock<CustomShader> = flow_shader!(
    r#"
static const float2 FLOW_HOME[5] = {
    float2(0.74, 0.52), float2(0.14, 0.86), float2(0.30, 0.14),
    float2(0.94, 0.92), float2(0.52, 0.02)
};

// params[0..5]: the colour and the radius of each cloud; params[5]: what is
// between them; params[6]: the edges; params[7].xy: how high those are.
float4 shade(ShaderInput input) {
    float2 uv = float2(input.uv.x, 1.0 - input.uv.y);
    float aspect = input.size.x / input.size.y;
    float2 p = float2(uv.x * aspect, uv.y);
    float t = input.time;
    float2 q = float2(
        flow_noise(p * 1.2 + float2(0.0, t * 0.05)),
        flow_noise(p * 1.2 + float2(3.7, 1.3 - t * 0.045)));
    p += (q - 0.5) * 0.75;
    float3 sum = params[5].xyz * 0.12;
    float weights = 0.12;
    [unroll] for (int k = 0; k < 5; k++) {
        float f = float(k);
        float2 center = float2(FLOW_HOME[k].x * aspect, FLOW_HOME[k].y)
            + float2(0.24 * aspect * sin(t * (0.07 + 0.017 * f) + f * 1.9),
                     0.22 * cos(t * (0.06 + 0.013 * f) + f * 2.7));
        float2 d = p - center;
        float w = exp(-dot(d, d) / (params[k].w * params[k].w));
        w = w * w * 2.5;
        sum += params[k].xyz * w;
        weights += w;
    }
    return flow_finish(input, sum / weights, params[6].xyz, params[7].xy);
}
"#
);

static NET: LazyLock<CustomShader> = flow_shader!(
    r#"
float4 net_weights(float t) {
    float s = 1.0 - t;
    return float4(s * s * s, 3.0 * t * t * t - 6.0 * t * t + 4.0,
        3.0 * s * s * s - 6.0 * s * s + 4.0, t * t * t) / 6.0;
}

// params[0..15]: the knots, five by three; params[15]: the edges. How high
// those are is in the alphas of the first two.
float4 shade(ShaderInput input) {
    float t = input.time;
    float2 p = input.uv;
    // Pulled about in long waves, each in the course of the one before.
    p += 0.13 * float2(sin(t * 0.17 + p.y * 4.6), cos(t * 0.14 + p.x * 3.9 + 0.9));
    p += 0.09 * float2(sin(t * 0.11 + p.y * 7.1 + 1.7), cos(t * 0.13 + p.x * 6.3 + 2.3));
    float2 from = p - 0.5;
    float turn = 0.75 * sin(t * 0.06) * exp(-dot(from, from) * 3.0);
    float s = sin(turn), c = cos(turn);
    p = 0.5 + float2(from.x * c - from.y * s, from.x * s + from.y * c);
    float2 g = p * float2(5.0, 3.0) - 0.5;
    float2 cell = floor(g);
    float4 wx = net_weights(g.x - cell.x), wy = net_weights(g.y - cell.y);
    float3 color = 0.0;
    for (int y = 0; y < 4; y++) {
        for (int x = 0; x < 4; x++) {
            int cx = clamp((int)cell.x + x - 1, 0, 4), cy = clamp((int)cell.y + y - 1, 0, 2);
            color += params[cy * 5 + cx].rgb * wx[x] * wy[y];
        }
    }
    float grey = dot(color, float3(0.2126, 0.7152, 0.0722));
    color = saturate(lerp(grey.xxx, color, 1.25));
    return flow_finish(input, color, params[15].xyz, float2(params[0].w, params[1].w));
}
"#
);

/// Compiles the shaders of this module before the first frame needs them.
pub fn prepare(window: &Window, cx: &App) {
    window.prepare_shader(&CLOUDS, cx);
    window.prepare_shader(&NET, cx);
}

/// How the colours flow.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FlowStyle {
    /// Clouds that noise stirs.
    #[default]
    Clouds,
    /// The cover as a net of colours that is pulled about.
    Mesh,
}

/// Everything about a cover that is seen of it here.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Colors {
    clouds: [(Rgb, f32); 5],
    knots: [Rgb; MESH * MESH_ROWS],
    base: Rgb,
    edge: Rgb,
}

/// The five colours that make the cover out, with the share of each. The most
/// colourful one is among them however little of it there is.
fn pick(palette: &Palette) -> [(Rgb, f32); 5] {
    const ALIKE: f32 = 0.085;
    let mut picked: Vec<(Rgb, f32)> = Vec::new();
    let vibrant = (palette.vibrant, 0.12);
    for (color, weight) in palette.colors.into_iter().chain([vibrant]) {
        if weight <= 0. {
            continue;
        }
        match picked.iter_mut().find(|it| distance(it.0, color) < ALIKE) {
            Some(near) => near.1 += weight,
            None => picked.push((color, weight)),
        }
    }
    picked.sort_by(|a, b| b.1.total_cmp(&a.1));
    let liveliest = picked
        .iter()
        .position(|it| distance(it.0, palette.vibrant) < ALIKE);
    if let Some(at) = liveliest.filter(|&at| at >= 5) {
        picked.swap(4, at);
    }
    let found = picked.len().clamp(1, 5);
    std::array::from_fn(|at| match picked.get(at) {
        Some(&color) => color,
        // Variations of what there is.
        None => {
            let (color, weight) = picked
                .get(at % found)
                .copied()
                .unwrap_or((palette.vibrant, 1.));
            let by = if at % 2 == 0 { 0.18 } else { -0.18 };
            let varied = color.0.map(|value| (value + by).clamp(0., 1.));
            (Rgb(varied), weight * 0.4)
        }
    })
}

impl Colors {
    fn new(palette: &Palette, appearance: Appearance) -> Self {
        let picked = pick(palette);
        let total: f32 = picked.iter().map(|(_, weight)| weight).sum();
        let clouds = Tone::Wash.apply_all(picked.map(|(color, _)| color), appearance);
        let base = Tone::Base.apply(palette.main[0], appearance);
        Self {
            clouds: std::array::from_fn(|at| {
                let share = picked[at].1 / total.max(0.001);
                (clouds[at], (0.5 + 0.55 * share.sqrt()).clamp(0.56, 0.95))
            }),
            knots: Tone::Wash.apply_all(palette.mesh, appearance),
            base,
            edge: match appearance {
                Appearance::Dark => Rgb(base.0.map(|value| value * 0.55)),
                Appearance::Light => Tone::Edge.apply(palette.main[0], appearance),
            },
        }
    }

    fn mix(self, other: Self, amount: f32) -> Self {
        Self {
            clouds: std::array::from_fn(|at| {
                let ((from, a), (to, b)) = (self.clouds[at], other.clouds[at]);
                (from.mix(to, amount), a + (b - a) * amount)
            }),
            knots: std::array::from_fn(|at| self.knots[at].mix(other.knots[at], amount)),
            base: self.base.mix(other.base, amount),
            edge: self.edge.mix(other.edge, amount),
        }
    }

    fn params(&self, style: FlowStyle, bands: (f32, f32)) -> [[f32; 4]; gpui::SHADER_PARAMS] {
        let mut params = [[0.; 4]; gpui::SHADER_PARAMS];
        let with = |Rgb([r, g, b]): Rgb, alpha: f32| [r, g, b, alpha];
        match style {
            FlowStyle::Clouds => {
                for (param, (color, radius)) in params.iter_mut().zip(self.clouds) {
                    *param = with(color, radius);
                }
                params[5] = with(self.base, 0.);
                params[6] = with(self.edge, 0.);
                params[7] = [bands.0, bands.1, 0., 0.];
            }
            FlowStyle::Mesh => {
                for (param, color) in params.iter_mut().zip(self.knots) {
                    *param = with(color, 0.);
                }
                (params[0][3], params[1][3]) = bands;
                params[15] = with(self.edge, 0.);
            }
        }
        params
    }
}

/// Fills its `relative` parent. While it only flows on, the window does that
/// without drawing anything again.
#[derive(IntoElement)]
pub struct Flow {
    palette: Palette,
    style: FlowStyle,
    moving: bool,
    bands: (Pixels, Pixels),
}

impl Flow {
    pub fn new(palette: Palette, style: FlowStyle, moving: bool) -> Self {
        Self {
            palette,
            style,
            moving,
            bands: (px(0.), px(0.)),
        }
    }

    /// How high the bars are that lie over its top and its bottom.
    pub fn bands(mut self, top: Pixels, bottom: Pixels) -> Self {
        self.bands = (top, bottom);
        self
    }
}

struct Flowing {
    clock: Coast,
    from: Colors,
    to: Colors,
    changed: Option<Instant>,
}

impl RenderOnce for Flow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let wanted = Colors::new(&self.palette, cx.theme().appearance);
        let moving = self.moving && !cx.reduce_motion();
        let state = window.use_keyed_state("flow", cx, |_, _| Flowing {
            clock: Coast::new(37., REST, moving),
            from: wanted,
            to: wanted,
            changed: None,
        });
        let changed = state.read(cx).changed;
        let done = changed.map_or(1., |changed| {
            motion::since(changed, FOLLOW, Easing::EaseOut, window, cx)
        });
        let (colors, clock) = state.update(cx, |state, _| {
            let shown = state.from.mix(state.to, done);
            if state.to != wanted {
                (state.from, state.to) = (shown, wanted);
                state.changed = Some(Instant::now());
                window.request_animation_frame();
            }
            state.clock.run(moving);
            (shown, state.clock)
        });
        if clock.is_turning() {
            window.request_animation_frame();
        }
        let (style, bands) = (self.style, self.bands);
        let field = canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, window: &mut Window, cx: &mut App| {
                let height = bounds.size.height.as_f32() * 2.;
                let bands = (bands.0.as_f32() / height, bands.1.as_f32() / height);
                let uniforms = ShaderUniforms {
                    params: colors.params(style, bands),
                    time: clock.time(),
                    time_rate: clock.speed(),
                };
                let shader = match style {
                    FlowStyle::Clouds => &CLOUDS,
                    FlowStyle::Mesh => &NET,
                };
                window.paint_shader(bounds, Corners::default(), shader, uniforms, cx);
            },
        );
        // There is nothing in it that half the pixels could not say.
        with_effect(
            field.absolute().top_0().left_0().size(relative(0.5)),
            Effect::new().origin(px(0.), px(0.)).scale(2.),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cover_of_one_colour_still_gives_five() {
        let mut palette = Palette::NEUTRAL;
        palette.colors = [(Rgb([0.; 3]), 0.); 8];
        palette.colors[0] = (Rgb([0.9, 0.9, 0.9]), 1.);
        palette.vibrant = Rgb([0.9, 0.9, 0.9]);
        let picked = pick(&palette);
        assert!(picked.iter().all(|(_, weight)| *weight > 0.));
        assert_ne!(picked[0].0, picked[1].0);
    }

    #[test]
    fn a_small_lively_colour_is_not_lost() {
        let mut palette = Palette::NEUTRAL;
        // Six colours that all weigh more.
        palette.colors = std::array::from_fn(|at| (Rgb([at as f32 / 8.; 3]), 0.16));
        palette.vibrant = Rgb([0.9, 0.1, 0.2]);
        let picked = pick(&palette);
        assert!(picked.iter().any(|(color, _)| *color == palette.vibrant));
    }
}
