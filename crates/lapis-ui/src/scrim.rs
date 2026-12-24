//! An overlay that keeps text on a picture readable, with a faint grain that
//! hides the banding in wide, dark gradients.

use std::sync::LazyLock;

use gpui::{
    App, Bounds, Corners, CustomShader, IntoElement, Pixels, RenderOnce, ShaderUniforms, Window,
    canvas, prelude::*,
};

use crate::Rgb;

static SHADER: LazyLock<CustomShader> = LazyLock::new(|| {
    CustomShader::new(
        r#"
float scrim_hash(float2 p) {
    p = frac(p * float2(123.34, 456.21));
    p += dot(p, p + 45.32);
    return frac(p.x * p.y);
}

// params[0]: the color, and its strength everywhere; params[1]: height and
// strength of the band at the top, strength of the grain; params[2]: height and
// strength of the two bands at the bottom; params[3]: the area around some text:
// left, right, middle, reach; params[4]: softness of its edge, and its strength;
// params[5].xy: the size in logical pixels.
float4 shade(ShaderInput input) {
    float2 p = input.uv * params[5].xy;
    float below = params[5].y - p.y;
    float clear = 1.0 - params[0].w;
    clear *= 1.0 - params[1].y * saturate(1.0 - p.y / max(params[1].x, 1.0));
    clear *= 1.0 - params[2].y * saturate(1.0 - below / max(params[2].x, 1.0));
    clear *= 1.0 - params[2].w * saturate(1.0 - below / max(params[2].z, 1.0));
    float2 near = float2(clamp(p.x, params[3].x, max(params[3].x, params[3].y)), params[3].z);
    float soft = max(params[4].x, 1.0);
    clear *= 1.0 - params[4].y * (1.0 - smoothstep(params[3].w - soft, params[3].w + soft, distance(p, near)));
    float alpha = 1.0 - clear;
    alpha += (scrim_hash(input.position.xy) - 0.5) * (2.0 / 255.0) * saturate(alpha * 16.0);
    float3 color = params[0].rgb;
    // Light grains are easier to see than dark ones, so they are fainter.
    float grain = scrim_hash(input.position.yx + 17.0) * 2.0 - 1.0;
    float grained = params[1].z * abs(grain) * (grain > 0.0 ? 0.35 : 1.0);
    float whole = grained + alpha * (1.0 - grained);
    color = (color * alpha * (1.0 - grained) + (grain > 0.0 ? 1.0 : 0.0) * grained) / max(whole, 0.0001);
    return float4(color, saturate(whole));
}
"#,
    )
});

/// Compiles the shader of this module before the first frame needs it.
pub fn prepare(window: &Window, cx: &App) {
    window.prepare_shader(&SHADER, cx);
}

/// An overlay that fills its `relative` parent. All strengths go from 0 to 1.
#[derive(IntoElement, Clone, Copy)]
pub struct Scrim {
    params: [[f32; 4]; 6],
}

impl Scrim {
    /// Covers the whole area with a color at the given strength.
    pub fn new(Rgb([r, g, b]): Rgb, strength: f32) -> Self {
        let mut params = [[0.; 4]; 6];
        params[0] = [r, g, b, strength];
        Self { params }
    }

    /// Adds a band at the top that fades out over `height`.
    pub fn top(mut self, height: Pixels, strength: f32) -> Self {
        (self.params[1][0], self.params[1][1]) = (height.as_f32(), strength);
        self
    }

    /// Adds two bands at the bottom; together they can give a steeper gradient.
    pub fn bottom(mut self, bands: [(Pixels, f32); 2]) -> Self {
        let [(high, weak), (low, strong)] = bands;
        self.params[2] = [high.as_f32(), weak, low.as_f32(), strong];
        self
    }

    pub fn grain(mut self, strength: f32) -> Self {
        self.params[1][2] = strength;
        self
    }

    /// Adds a soft area around some text, whose bounds are relative to the
    /// parent.
    pub fn around(mut self, text: Bounds<Pixels>, strength: f32) -> Self {
        let (width, height) = (text.size.width.as_f32(), text.size.height.as_f32());
        let reach = height / 2. + 26.;
        let left = text.left().as_f32();
        self.params[3] = [
            left,
            left + (width - reach * 0.7).max(0.),
            text.center().y.as_f32(),
            reach,
        ];
        self.params[4] = [reach * 0.8, strength, 0., 0.];
        self
    }
}

impl RenderOnce for Scrim {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, window: &mut Window, cx: &mut App| {
                let mut params = [[0.; 4]; gpui::SHADER_PARAMS];
                params[..self.params.len()].copy_from_slice(&self.params);
                params[5][0] = bounds.size.width.as_f32();
                params[5][1] = bounds.size.height.as_f32();
                let uniforms = ShaderUniforms {
                    params,
                    time: 0.,
                    time_rate: 0.,
                };
                window.paint_shader(bounds, Corners::default(), &SHADER, uniforms, cx);
            },
        )
        .absolute()
        .inset_0()
    }
}
