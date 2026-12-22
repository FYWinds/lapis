use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, App, Div, IntoElement, Length, RenderOnce, StyleRefinement,
    Window, div, prelude::*, pulsating_between,
};

use crate::{ActiveTheme, ComponentMeta, ComponentUse, component_meta};

static META: ComponentMeta = component_meta!("Skeleton");

/// A block that stands in for content still loading. It has no size or
/// corners of its own: give it the geometry of what it replaces.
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

    /// In place of a line of text.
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
        // Every skeleton breathes on one shared clock, so a screen of them
        // pulses together; a slow pulse needs no more than 30 frames a second.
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
