//! Light along the rim of something round, the same light that shows on the
//! player bar how far a song is.

use std::f32::consts::{FRAC_PI_2, PI};
use std::sync::LazyLock;

use gpui::{
    App, Bounds, Corners, CustomShader, Hsla, IntoElement, RenderOnce, Rgba, ShaderUniforms,
    Window, canvas, point, prelude::*, px, size, white,
};

use crate::ActiveTheme;

/// The shader draws this far beyond the circle, for the glow.
const MARGIN: f32 = 72.;
/// How wide the light is, and how wide and how soft the glow, in parts of the
/// diameter.
const CORE: f32 = 0.0042;
const GLOW: f32 = 0.015;
const SOFT: f32 = 0.05;
/// How soft the light itself is around its line.
const HALO: f32 = 4.;

static SHADER: LazyLock<CustomShader> = LazyLock::new(|| {
    CustomShader::new(
        r#"
// params[0]: middle and radius of the circle, device pixels per logical pixel;
// params[1]: the angle the light starts at, how far it goes from there, half
// the width of the light and of its glow; params[2]: how soft the glow is, how
// soft the light, and opacity; params[3]: the colour of the light; params[4]: that of the glow.

static const float ARC_TURN = 6.28318531;

float2 arc_point(float angle) {
    return params[0].xy + params[0].z * float2(cos(angle), sin(angle));
}

// How much of a line `half_width` wide to each side is left after a blur.
float arc_blurred(float d, float half_width, float sigma) {
    float k = 1.2 / (sigma * 1.41421356);
    return 0.5 * (tanh((half_width - d) * k) + tanh((half_width + d) * k));
}

void arc_over(inout float4 under, float3 color, float alpha) {
    under.rgb = color * alpha + under.rgb * (1.0 - alpha);
    under.a = alpha + under.a * (1.0 - alpha);
}

float4 shade(ShaderInput input) {
    float pixel = 1.0 / params[0].w;
    float2 p = input.position.xy * pixel;
    float2 v = p - params[0].xy;
    float lit = params[1].y;
    float along = atan2(v.y, v.x) - params[1].x;
    // The far side of the circle belongs to the nearer end.
    float opposite = 0.5 * (ARC_TURN + lit);
    along -= ARC_TURN * floor((along + ARC_TURN - opposite) / ARC_TURN);
    float d = abs(length(v) - params[0].z);
    if (along < 0.0) d = distance(p, arc_point(params[1].x));
    if (along > lit) d = distance(p, arc_point(params[1].x + lit));

    // The light brightens towards its head.
    float strength = lerp(0.45, 1.0, saturate(along / (0.7 * lit)));
    float4 result = 0.0;
    arc_over(result, params[4].rgb, arc_blurred(d, params[1].w, params[2].x) * strength);
    arc_over(result, params[4].rgb, arc_blurred(d, params[1].z, params[2].y) * strength);
    arc_over(result, params[3].rgb, saturate((params[1].z - d) / pixel + 0.5) * strength);
    float at_head = distance(p, arc_point(params[1].x + lit));
    arc_over(result, params[3].rgb, 0.5 * exp(-at_head * at_head / 14.0));

    result.a = max(result.a, 0.0001);
    return float4(result.rgb / result.a, result.a * params[2].z);
}
"#,
    )
});

/// Mount it in something `relative` that is round; it lies over it and catches
/// nothing.
#[derive(IntoElement)]
pub struct ArcLight {
    progress: f32,
    opacity: f32,
    turn: f32,
}

impl ArcLight {
    /// The light goes clockwise along the top, over `turn` of the whole circle
    /// once `progress` is 1.
    pub fn new(turn: f32, progress: f32) -> Self {
        Self {
            progress,
            opacity: 1.,
            turn,
        }
    }

    pub fn opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity;
        self
    }

    /// Compiles the shader in the background, before the first frame needs it.
    pub fn prepare(window: &Window, cx: &App) {
        window.prepare_shader(&SHADER, cx);
    }
}

impl RenderOnce for ArcLight {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let part = |color: Hsla, amount: f32| -> [f32; 4] {
            let Rgba { r, g, b, .. } = color.into();
            let mix = |value: f32| value + (1. - value) * amount;
            [mix(r), mix(g), mix(b), 1.]
        };
        let core = part(
            if theme.is_dark() {
                white()
            } else {
                theme.accent
            },
            0.,
        );
        let glow = part(theme.accent, 0.25);
        let sweep = self.turn * 2. * PI;
        let lit = sweep * self.progress;
        canvas(
            |_, _, _| {},
            move |bounds, (), window, cx| {
                if lit <= 0. || self.opacity <= 0. {
                    return;
                }
                let width = bounds.size.width.as_f32();
                let radius = width / 2.;
                // Only the strip the light can reach.
                let height = radius * (1. - (sweep / 2.).cos()) + 2. * MARGIN;
                let mut params = [[0.; 4]; gpui::SHADER_PARAMS];
                params[0] = [
                    radius + MARGIN,
                    radius + MARGIN,
                    radius,
                    window.scale_factor(),
                ];
                params[1] = [
                    -FRAC_PI_2 - sweep / 2.,
                    lit,
                    width * CORE / 2.,
                    width * GLOW / 2.,
                ];
                params[2] = [width * SOFT, HALO, self.opacity, 0.];
                params[3] = core;
                params[4] = glow;
                let drawn = Bounds::new(
                    bounds.origin - point(px(MARGIN), px(MARGIN)),
                    size(px(width + 2. * MARGIN), px(height)),
                );
                let uniforms = ShaderUniforms {
                    params,
                    time: 0.,
                    time_rate: 0.,
                };
                window.paint_shader(drawn, Corners::default(), &SHADER, uniforms, cx);
            },
        )
        .absolute()
        .inset_0()
        .size_full()
    }
}
