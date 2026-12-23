use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, App, Div, IntoElement, Length, RenderOnce, StyleRefinement,
    Window, div, prelude::*, pulsating_between,
};

use crate::{ActiveTheme, ComponentMeta, ComponentUse, component_meta};

static META: ComponentMeta = component_meta!("Skeleton");

/// A placeholder block for content that is still loading. It has no size or
/// corners of its own: give it the geometry of the content.
#[derive(IntoElement)]
pub struct Skeleton {
    base: Div,
    usage: ComponentUse,
}

impl Skeleton {
    #[track_caller]
    pub fn new() -> Self {
        Self {
            base: div(),
            usage: ComponentUse::new(&META),
        }
    }

    /// Placeholder for a line of text.
    #[track_caller]
    pub fn bar(width: impl Clone + Into<Length>, height: impl Clone + Into<Length>) -> Self {
        Self::new().w(width).h(height).rounded_full()
    }
}

impl Default for Skeleton {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl Styled for Skeleton {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl RenderOnce for Skeleton {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        // All skeletons share one clock, so that they pulse together. The pulse
        // is slow enough for 30 frames per second.
        let pulse = Animation::new(Duration::from_millis(2800))
            .repeat_synced()
            .with_max_fps(30.)
            .with_easing(pulsating_between(0.5, 1.));
        self.usage
            .tag(self.base.bg(cx.theme().ink(0.1)).with_animation(
                "skeleton",
                pulse,
                |block, opacity| block.opacity(opacity),
            ))
    }
}
