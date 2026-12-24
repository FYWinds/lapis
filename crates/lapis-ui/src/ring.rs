use std::f32::consts::TAU;
use std::time::Duration;

use gpui::{
    App, Bounds, ElementId, Hsla, IntoElement, LineCap, PathBuilder, PathStyle, Pixels, RenderOnce,
    StrokeOptions, Window, canvas, point, prelude::*, px,
};
use gpui_base::{Easing, Transition, transition};

use crate::{ActiveTheme, ComponentMeta, ComponentUse, component_meta};

static META: ComponentMeta = component_meta!("ProgressRing");

const THICKNESS: f32 = 2.5;

/// A circular progress indicator, about the size of an icon.
#[derive(IntoElement)]
pub struct ProgressRing {
    id: ElementId,
    part: f32,
    size: Pixels,
    thickness: f32,
    quiet: bool,
    usage: ComponentUse,
}

impl ProgressRing {
    /// `part` goes from 0 to 1.
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, part: f32, size: Pixels) -> Self {
        Self {
            id: id.into(),
            part: part.clamp(0., 1.),
            size,
            thickness: THICKNESS,
            quiet: false,
            usage: ComponentUse::new(&META),
        }
    }

    pub fn thickness(mut self, thickness: f32) -> Self {
        self.thickness = thickness;
        self
    }

    /// Leaves out the accent color, while the task is not running.
    pub fn quiet(mut self, quiet: bool) -> Self {
        self.quiet = quiet;
        self
    }
}

/// An arc from the top, clockwise.
fn arc(bounds: Bounds<Pixels>, thickness: f32, part: f32, color: Hsla, window: &mut Window) {
    // Line segments this short look round.
    const STEPS: f32 = 48.;
    let middle = bounds.center();
    let radius = bounds.size.width / 2. - px(thickness / 2.);
    let at = |turn: f32| {
        let (sin, cos) = (turn * TAU).sin_cos();
        point(middle.x + radius * sin, middle.y - radius * cos)
    };
    let options = StrokeOptions {
        line_width: thickness,
        line_cap: LineCap::Round,
        ..StrokeOptions::default()
    };
    let mut path = PathBuilder::default().with_style(PathStyle::Stroke(options));
    path.move_to(at(0.));
    let steps = (part * STEPS).ceil() as usize;
    for step in 1..=steps {
        path.line_to(at((step as f32 / STEPS).min(part)));
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

impl RenderOnce for ProgressRing {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let part = transition(
            (self.id, "part"),
            self.part,
            Transition::new(Duration::from_millis(240)).easing(Easing::Linear),
            window,
            cx,
        );
        let theme = cx.theme();
        let color = if self.quiet {
            theme.text_secondary
        } else {
            theme.accent
        };
        let (track, thickness) = (theme.ink(0.12), self.thickness);
        let ring = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                arc(bounds, thickness, 1., track, window);
                if part > 0. {
                    arc(bounds, thickness, part, color, window);
                }
            },
        )
        .flex_none()
        .size(self.size);
        self.usage.tag(ring)
    }
}
