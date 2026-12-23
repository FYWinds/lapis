//! The playback progress as a thin line along the edge of the item it plays from.

use std::panic::Location;
use std::sync::LazyLock;

use gpui::{
    App, Bounds, Corners, CustomShader, Element, ElementId, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, Rgba, ShaderUniforms, Style, Window, px, relative,
};

use crate::{ActiveTheme, Progress};

static SHADER: LazyLock<CustomShader> = LazyLock::new(|| {
    CustomShader::new(
        r#"
// params[0]: position, distance it moves per second and length of the line, in
// device pixels; params[1]: its color.
float4 shade(ShaderInput input) {
    float at = clamp(params[0].x + params[0].y * input.time, 0.0, params[0].z);
    float4 color = params[1];
    color.a = max(color.a * saturate(at - input.position.x + 0.5), 0.0001);
    return color;
}
"#,
    )
});

/// Compiles the shader of this module before the first frame needs it.
pub fn prepare(window: &Window, cx: &App) {
    window.prepare_shader(&SHADER, cx);
}

/// Fills the width of its parent and is two pixels high. The shader moves it, so
/// only the line itself is redrawn during playback.
#[derive(IntoElement)]
pub struct ProgressLine(pub Progress);

impl gpui::RenderOnce for ProgressLine {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        Line(self.0)
    }
}

struct Line(Progress);

impl Element for Line {
    type RequestLayoutState = ();
    type PrepaintState = ();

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
        style.size.height = px(2.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        _prepaint: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let width = bounds.size.width.as_f32() * window.scale_factor();
        let rate = self.0.rate();
        let Rgba { r, g, b, a } = cx.theme().accent.into();
        let mut params = [[0.; 4]; gpui::SHADER_PARAMS];
        params[0] = [self.0.fraction() * width, rate * width, width, 0.];
        params[1] = [r, g, b, a];
        let uniforms = ShaderUniforms {
            params,
            time: 0.,
            time_rate: if rate > 0. { 1. } else { 0. },
        };
        window.paint_shader(bounds, Corners::default(), &SHADER, uniforms, cx);
    }
}
