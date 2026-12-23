use std::time::{Duration, Instant};

use gpui::{App, ElementId, IntoElement, RenderOnce, Window, div, prelude::*, px, relative};
use gpui_base::{Easing, Transition, transition};

use crate::{ActiveTheme, ComponentMeta, ComponentUse, component_meta, motion};

static META: ComponentMeta = component_meta!("ProgressBar");

/// Duration of one pass of the animation for tasks of unknown length.
const ACROSS: Duration = Duration::from_millis(1300);
/// Fraction of the bar that the moving piece covers.
const PIECE: f32 = 0.3;

/// The progress of a running task.
#[derive(IntoElement)]
pub struct ProgressBar {
    id: ElementId,
    part: f32,
    quiet: bool,
    busy: bool,
    usage: ComponentUse,
}

impl ProgressBar {
    /// `part` goes from 0 to 1.
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, part: f32) -> Self {
        Self {
            id: id.into(),
            part: part.clamp(0., 1.),
            quiet: false,
            busy: false,
            usage: ComponentUse::new(&META),
        }
    }

    /// Leaves out the accent color, while the task is not running.
    pub fn quiet(mut self, quiet: bool) -> Self {
        self.quiet = quiet;
        self
    }

    /// Shows a moving piece, for tasks of unknown length.
    pub fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }
}

impl RenderOnce for ProgressBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let part = transition(
            (self.id.clone(), "part"),
            self.part,
            Transition::new(Duration::from_millis(360)).easing(Easing::Linear),
            window,
            cx,
        );
        let since = window.use_keyed_state((self.id.clone(), "since"), cx, |_, _| Instant::now());
        let (left, width) = if self.busy {
            let round = since.read(cx).elapsed().as_secs_f32() / ACROSS.as_secs_f32();
            if cx.reduce_motion() {
                (0.5 - PIECE / 2., PIECE)
            } else {
                window.request_animation_frame();
                let way = motion::EMPHASIZED_OUT.sample(round.fract());
                (-PIECE + way * (1. + PIECE), PIECE)
            }
        } else {
            (0., part)
        };
        let theme = cx.theme();
        let ink = if self.quiet {
            theme.text_tertiary
        } else {
            theme.accent
        };
        let bar = div()
            .id(self.id)
            .relative()
            .w_full()
            .h(px(4.))
            .rounded_full()
            .overflow_hidden()
            .bg(theme.track)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(relative(left))
                    .w(relative(width))
                    .rounded_full()
                    .bg(ink),
            );
        self.usage.props(|| format!("part={part:.2}")).tag(bar)
    }
}
