use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, Context, FrameStats, Hsla, IntoElement, Pixels, Render, Task, Window, canvas, div,
    fill, point, prelude::*, px, relative, size,
};
use lapis_ui::{ActiveTheme, Button, IconName, Toggle, clipboard};

use crate::State;
use crate::text::frames as text;

/// How often the page is updated.
const REFRESH: Duration = Duration::from_millis(500);
const CHART_HEIGHT: f32 = 96.;
/// Frames that take longer than this reach the top of the chart.
const CHART_MAX: Duration = Duration::from_millis(16);
/// The number of frames that gpui keeps.
const CHART_FRAMES: usize = 240;

/// The page about how long frames take.
pub struct FramesPage {
    /// Draws the window at every refresh of the display.
    is_continuous: bool,
    refreshing: Task<()>,
}

/// A duration measured in every frame.
struct Measure {
    name: fn() -> &'static str,
    /// The name in reports.
    id: &'static str,
    /// `None` if the frame has no such value.
    of: fn(&FrameStats) -> Option<Duration>,
}

static MEASURES: [Measure; 3] = [
    Measure {
        name: text::build,
        id: "build",
        of: |frame| frame.build,
    },
    Measure {
        name: text::submit,
        id: "submit",
        of: |frame| Some(frame.submit),
    },
    Measure {
        name: text::gpu,
        id: "gpu",
        of: |frame| frame.gpu,
    },
];

impl Measure {
    /// The latest, average, lowest and highest value.
    fn summary(&self, frames: &[FrameStats]) -> Option<[String; 4]> {
        let times: Vec<_> = frames.iter().filter_map(self.of).collect();
        let latest = *times.last()?;
        let average = times.iter().sum::<Duration>() / times.len() as u32;
        let least = *times.iter().min()?;
        let most = *times.iter().max()?;
        let times = [latest, average, least, most];
        Some(times.map(|time| format!("{:.2} ms", time.as_secs_f32() * 1000.)))
    }
}

impl FramesPage {
    pub fn new() -> Self {
        Self {
            is_continuous: false,
            refreshing: Task::ready(()),
        }
    }

    /// Starts or stops collecting timings and updating the page.
    pub fn watch(&mut self, watching: bool, window: &mut Window, cx: &mut Context<Self>) {
        window.collect_frame_stats(watching);
        self.refreshing = if watching {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(REFRESH).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            })
        } else {
            Task::ready(())
        };
    }

    /// The environment and the contents of the table, for bug reports.
    fn report(window: &Window, cx: &App) -> String {
        let environment = (cx.global::<State>().environment)(window);
        let frames: Vec<_> = window.frame_stats().collect();
        let count = format!("{} frames: latest, average, lowest, highest", frames.len());
        let measures = MEASURES.iter().filter_map(|measure| {
            let values = measure.summary(&frames)?;
            Some(format!("{}: {}", measure.id, values.join(", ")))
        });
        let lines = [environment, count].into_iter().chain(measures);
        lines.collect::<Vec<_>>().join("\n")
    }
}

impl Render for FramesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.is_continuous {
            window.request_animation_frame();
        }
        let frames: Vec<_> = window.frame_stats().collect();
        let theme = cx.theme();
        let colors = [theme.accent, theme.accent.opacity(0.45), theme.gold];
        let now = Instant::now();
        let is_recent = |frame: &&FrameStats| now - frame.presented_at < Duration::from_secs(1);
        let rate = frames.iter().rev().take_while(is_recent).count();
        let secondary = theme.text_secondary;
        let table = table(&frames, colors, secondary);
        let every = Toggle::new("every", self.is_continuous).on_change({
            let page = cx.entity();
            move |on, _, cx| {
                page.update(cx, |page, cx| {
                    page.is_continuous = on;
                    cx.notify();
                });
            }
        });
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(text::rate(rate))
            .child(
                div()
                    .h(px(CHART_HEIGHT))
                    .rounded(theme.radius_sm)
                    .bg(theme.ink(0.05))
                    .overflow_hidden()
                    .child(chart(frames, colors)),
            )
            .child(table)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .child(text::every())
                            .child(div().text_color(secondary).child(text::every_hint())),
                    )
                    .child(every),
            )
            .child(div().text_color(theme.text_tertiary).child(text::note()))
            .child(
                div().flex().child(
                    Button::new("copy-report", text::copy())
                        .small()
                        .icon(IconName::Copy)
                        .on_click(|_, window, cx| {
                            clipboard::write(Self::report(window, cx), cx);
                        }),
                ),
            )
    }
}

/// A bar for each frame, the latest at the right: CPU time from the bottom, in
/// its two parts, and a mark at the height of the GPU time.
fn chart(frames: Vec<FrameStats>, colors: [Hsla; 3]) -> impl IntoElement {
    let paint = move |bounds: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
        let step = bounds.size.width / CHART_FRAMES as f32;
        let height = |time: Duration| {
            bounds.size.height * (time.as_secs_f32() / CHART_MAX.as_secs_f32()).min(1.)
        };
        let [build_color, submit_color, gpu_color] = colors;
        for (age, frame) in frames.iter().rev().enumerate() {
            let left = bounds.right() - step * (age + 1) as f32;
            let mut bar = |from: Pixels, to: Pixels, color| {
                let corner = point(left, bounds.bottom() - to);
                window.paint_quad(fill(Bounds::new(corner, size(step, to - from)), color));
            };
            let build = height(frame.build.unwrap_or_default());
            let total = height(frame.build.unwrap_or_default() + frame.submit);
            bar(px(0.), build, build_color);
            bar(build, total, submit_color);
            if let Some(gpu) = frame.gpu.map(height) {
                bar(gpu, gpu + px(1.5), gpu_color);
            }
        }
    };
    canvas(|_, _, _| (), paint).size_full()
}

fn table(frames: &[FrameStats], colors: [Hsla; 3], secondary: Hsla) -> impl IntoElement + use<> {
    let line = || div().flex().items_center().gap(px(8.));
    let cell = || div().w(relative(0.17)).flex_none().text_right();
    let heads = [text::latest(), text::average(), text::least(), text::most()];
    let header = line()
        .text_color(secondary)
        .child(div().flex_1())
        .children(heads.map(|head| cell().child(head)));
    let rows = MEASURES.iter().zip(colors).map(|(measure, color)| {
        let mark = div().flex_none().size(px(8.)).rounded_full();
        let values = measure.summary(frames);
        let values = values.unwrap_or_else(|| std::array::from_fn(|_| "–".to_owned()));
        line()
            .child(mark.bg(color))
            .child(div().flex_1().child((measure.name)()))
            .children(values.map(|value| cell().child(value)))
    });
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(header)
        .children(rows)
}
