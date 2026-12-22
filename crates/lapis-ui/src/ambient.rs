//! Colour from covers behind the interface: a faint wash of the playing cover
//! under the whole window, and a colour fading out from the top of a page.
//!
//! Both are shaders because they are wide, dark gradients: without a dither
//! they show bands.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, Corners, CustomShader, IntoElement, Pixels, RenderOnce, ShaderUniforms, Window,
    canvas, point, prelude::*, px, relative,
};
use gpui_base::Easing;

use crate::palette::{Palette, Rgb, Tone};
use crate::{ActiveTheme, Appearance, PageScroll, motion};

static WASH: LazyLock<CustomShader> = LazyLock::new(|| {
    CustomShader::new(
        r#"
float wash_noise(float2 p) {
    p = frac(p * float2(123.34, 456.21));
    p += dot(p, p + 45.32);
    return frac(p.x * p.y);
}

// An ellipse of colour, fading evenly to nothing at `reach` of its radius.
float3 wash_spot(float3 under, float2 uv, float2 center, float2 radius, float reach, float4 color) {
    float fade = saturate(1.0 - length((uv - center) / radius) / reach);
    return lerp(under, color.rgb, color.a * fade);
}

// params[0..3]: the cover's colours, alpha is their strength; params[3]: the
// window's colour, alpha is how much of it lies over the wash.
float4 shade(ShaderInput input) {
    float2 uv = input.uv;
    float3 color = params[3].rgb;
    color = wash_spot(color, uv, float2(0.00, 1.00), float2(0.50, 0.60), 0.70, params[2] * float4(1, 1, 1, 0.7));
    color = wash_spot(color, uv, float2(0.62, 1.00), float2(0.80, 0.70), 0.72, params[0] * float4(1, 1, 1, 0.7));
    color = wash_spot(color, uv, float2(0.94, 0.06), float2(0.60, 0.55), 0.70, params[1] * float4(1, 1, 1, 0.8));
    color = wash_spot(color, uv, float2(0.06, 0.10), float2(0.70, 0.60), 0.72, params[0]);
    color = lerp(color, params[3].rgb, params[3].a);
    color += (wash_noise(input.position) - 0.5) / 255.0;
    return float4(color, 1.0);
}
"#,
    )
});

static TINT: LazyLock<CustomShader> = LazyLock::new(|| {
    CustomShader::new(
        r#"
float tint_noise(float2 p) {
    p = frac(p * float2(123.34, 456.21));
    p += dot(p, p + 45.32);
    return frac(p.x * p.y);
}

// params[0]: the colour and its strength at the top.
float4 shade(ShaderInput input) {
    float y = input.uv.y;
    float fade = y < 0.48 ? lerp(1.0, 0.42, y / 0.48) : lerp(0.42, 0.0, (y - 0.48) / 0.52);
    float alpha = params[0].a * fade;
    // Where little colour is laid on, a step of its alpha is what bands.
    alpha += (tint_noise(input.position) - 0.5) / 96.0 * saturate(fade * 8.0);
    return float4(params[0].rgb, saturate(alpha));
}
"#,
    )
});

/// Compiles the shaders of this module before the first frame needs them.
pub fn prepare(window: &Window, cx: &App) {
    window.prepare_shader(&WASH, cx);
    window.prepare_shader(&TINT, cx);
}

fn uniforms(colors: &[[f32; 4]]) -> ShaderUniforms {
    let mut params = [[0.; 4]; gpui::SHADER_PARAMS];
    params[..colors.len()].copy_from_slice(colors);
    ShaderUniforms {
        params,
        time: 0.,
        time_rate: 0.,
    }
}

fn with_alpha(Rgb([r, g, b]): Rgb, alpha: f32) -> [f32; 4] {
    [r, g, b, alpha]
}

/// How long the wash takes to follow a new cover.
const FOLLOW: Duration = Duration::from_millis(900);

/// What a [`Wash`] is changing between.
struct Fade {
    from: Palette,
    to: Palette,
    changed: Option<Instant>,
}

/// The window's background: its own colour with a faint light of the playing
/// cover's colours. The bottom layer of the shell; a new palette fades in.
#[derive(IntoElement)]
pub struct Wash {
    palette: Palette,
}

impl Wash {
    pub fn new(palette: Palette) -> Self {
        Self { palette }
    }
}

impl RenderOnce for Wash {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = self.palette;
        let fade = window.use_keyed_state("wash", cx, |_, _| Fade {
            from: palette,
            to: palette,
            changed: None,
        });
        let (from, to, changed) = {
            let fade = fade.read(cx);
            (fade.from, fade.to, fade.changed)
        };
        let progress = changed.map_or(1., |changed| {
            motion::since(changed, FOLLOW, Easing::EaseOut, window, cx)
        });
        let shown = from.mix(to, progress);
        if to != palette {
            // Its observer draws again, from what is on screen now.
            fade.update(cx, |fade, cx| {
                *fade = Fade {
                    from: shown,
                    to: palette,
                    changed: Some(Instant::now()),
                };
                cx.notify();
            });
        }

        let theme = cx.theme();
        let appearance = theme.appearance;
        let base = Rgb::from(theme.window);
        let (strength, veil) = match appearance {
            Appearance::Dark => (0.55, 0.60),
            Appearance::Light => (0.40, 0.66),
        };
        let color =
            |index: usize| with_alpha(Tone::Wash.apply(shown.main[index], appearance), strength);
        let uniforms = uniforms(&[color(0), color(1), color(2), with_alpha(base, veil)]);
        canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, window: &mut Window, cx: &mut App| {
                window.paint_shader(bounds, Corners::default(), &WASH, uniforms, cx);
            },
        )
        .absolute()
        .inset_0()
        .size(relative(1.))
    }
}

/// How long the colour of one page takes to give way to that of the next.
const TURN: Duration = Duration::from_millis(420);

/// A colour at the top of a page, how strong it is and how far the page is
/// scrolled.
type Laid = (Rgb, f32, Pixels);

/// The colour of the page on screen, and what it takes over from.
#[derive(Default)]
struct Turn {
    page: Option<PageScroll>,
    color: Option<Rgb>,
    since: Option<Instant>,
    before: Option<Laid>,
}

impl Turn {
    fn follow(&mut self, page: &PageScroll, window: &mut Window, cx: &App) -> [Option<Laid>; 2] {
        let done = |since: Option<Instant>, window: &mut Window| {
            since.map_or(1., |since| {
                motion::since(since, TURN, Easing::EaseOut, window, cx)
            })
        };
        let color = page.tint();
        if self.page.as_ref() != Some(page) || self.color != color {
            let left = self.page.as_ref().map_or(px(0.), |page| page.offset());
            let strength = done(self.since, window);
            *self = Self {
                page: Some(page.clone()),
                color,
                since: Some(Instant::now()),
                before: self.color.map(|color| (color, strength, left)),
            };
        }
        let done = done(self.since, window);
        let before = self
            .before
            .map(|(color, strength, left)| (color, strength * (1. - done), left));
        [before, color.map(|color| (color, done, page.offset()))]
    }
}

/// The colour of a page's cover from its top down, fading out. Laid under the
/// page across the whole window, also under the glass, and scrolled away with
/// the page. There is one for all pages, so that the colour of the last one
/// can fade into that of the next.
#[derive(IntoElement)]
pub struct PageTint {
    page: PageScroll,
}

impl PageTint {
    const HEIGHT: f32 = 440.;

    /// `page` is the scroll of the page on screen.
    pub fn new(page: &PageScroll) -> Self {
        Self { page: page.clone() }
    }
}

impl RenderOnce for PageTint {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let appearance = cx.theme().appearance;
        let strength = match appearance {
            Appearance::Dark => 0.90,
            Appearance::Light => 0.85,
        };
        let turn = window
            .use_keyed_state("page-tint", cx, |_, _| {
                Rc::new(RefCell::new(Turn::default()))
            })
            .read(cx)
            .clone();
        let page = self.page;
        canvas(
            |_, _, _| (),
            move |bounds: Bounds<Pixels>, (), window: &mut Window, cx: &mut App| {
                // Not before painting: a cached page renders as late as in
                // prepaint, and may scroll itself or change its colour then.
                let laid = turn.borrow_mut().follow(&page, window, cx);
                for (color, opacity, scrolled) in laid.into_iter().flatten() {
                    if opacity <= 0. || scrolled >= bounds.size.height {
                        continue;
                    }
                    let color = Tone::Header.apply(color, appearance);
                    let uniforms = uniforms(&[with_alpha(color, strength * opacity)]);
                    let top = point(bounds.left(), bounds.top() - scrolled);
                    let bounds = Bounds::new(top, bounds.size);
                    window.paint_shader(bounds, Corners::default(), &TINT, uniforms, cx);
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .w_full()
        .h(px(Self::HEIGHT))
    }
}
