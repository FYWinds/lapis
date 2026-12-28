//! The window of the lyrics on the taskbar. It is as large as the taskbar, and
//! the lyrics move within it.

use gpui::{
    App, Context, Effect, ElementId, Entity, IntoElement, MouseButton, Pixels, Render,
    Subscription, Task, Window, canvas, div, point, prelude::*, px, size, with_effect,
};
use gpui_base::{Easing, Transition, transition};
use lapis_store::settings::{DesktopAlignment, SecondLine};
use lapis_ui::{Palette, motion};
use windows::Win32::Foundation::RECT;

use super::TaskbarLyrics;
use crate::desktop::{
    is_taskbar_light,
    lyrics::{
        ink::Ink,
        lines::{Frame, Halo, Lines, Next, ShowsLines},
        text::REST,
    },
    show_main, tray_menu,
    window::Handle,
};
use crate::seams;
use crate::services::services;

/// How far the area for clicks extends beyond the text.
const AROUND: f32 = 6.;

/// The lines on a taskbar with this height.
pub fn frame(length: Pixels, height: Pixels, second: SecondLine, at: DesktopAlignment) -> Frame {
    let tall = height.as_f32();
    let first = if second == SecondLine::None {
        0.36
    } else {
        0.32
    };
    Frame {
        area: size(length, height),
        first: tall * first,
        second: tall * 0.24,
        gap: 0.,
        inset: 0.,
        // Smaller text would be hard to read.
        shrinks: 1.,
        is_vertical: false,
        alignment: at,
    }
}

pub struct TaskbarView {
    owner: Entity<TaskbarLyrics>,
    lines: Lines,
    waking: Task<()>,
    _watching: ([Subscription; 2], [Subscription; 3]),
}

impl ShowsLines for TaskbarView {
    fn lines(&mut self) -> &mut Lines {
        &mut self.lines
    }

    fn is_seen(&self, cx: &App) -> bool {
        self.owner.read(cx).is_visible()
    }
}

impl TaskbarView {
    pub fn new(owner: &Entity<TaskbarLyrics>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let own = [
            cx.observe(owner, |this, _, cx| {
                this.lines.outdate();
                cx.notify();
            }),
            cx.observe_window_bounds(window, |_, _, cx| cx.notify()),
        ];
        Self {
            owner: owner.clone(),
            lines: Lines::new(cx),
            waking: Task::ready(()),
            _watching: (own, Self::watch(cx)),
        }
    }
}

impl Render for TaskbarView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (is_visible, place, jumps, look) = {
            let owner = self.owner.read(cx);
            let look = owner.look().clone();
            (owner.is_visible(), owner.last_place(), owner.jumps(), look)
        };
        let whole = transition("whole", f32::from(is_visible), motion::fade(), window, cx);
        seams::count_frame(window, cx);
        if whole == 0. && !is_visible {
            // The window is drawn again when anything changes that was read here,
            // such as the playback, which changes every second.
            self.waking = Task::ready(());
            return div().into_any_element();
        }
        let rests = !services(cx).playback.read(cx).is_playing();
        let rest = Transition::new(motion::paced(REST)).easing(Easing::EaseOut);
        let rest = transition("rest", f32::from(rests), rest, window, cx);
        // Another ID starts at the new place without moving there.
        let scale = window.scale_factor();
        let mut slide = |id: &'static str, to: i32| {
            let id = ElementId::from((id, jumps));
            transition(id, to as f32 / scale, motion::enter(), window, cx)
        };
        let start = slide("start", place.start);
        let end = slide("end", place.end);

        let is_light = is_taskbar_light(cx);
        let ink = |cover: Option<&Palette>| Ink::on_taskbar(look.color, cover, is_light);
        self.lines.mix(look.color, ink, window, cx);
        let height = window.viewport_size().height;
        let frame = frame(
            px(end - start),
            height,
            look.second_line,
            look.taskbar_position,
        );
        let next = (self.lines).step(frame, look.second_line, is_visible, window, cx);
        self.waking = next.wake(cx);
        if next == Next::Frame && whole > 0. {
            window.request_animation_frame();
        }
        if let Some(text) = self.lines.extent() {
            let from = ((start + text.left().as_f32() - AROUND) * scale).floor() as i32;
            let to = ((start + text.right().as_f32() + AROUND) * scale).ceil() as i32;
            self.owner
                .update(cx, |owner, cx| owner.uncover(from, to, cx));
        }

        let view = cx.entity();
        let text = canvas(
            |_, _, _| {},
            move |_, (), window, cx| {
                view.update(cx, |this, cx| {
                    let origin = point(px(start), px(0.));
                    this.lines.paint(origin, Halo::None, rest, window, cx);
                });
            },
        );
        let content = div()
            .id("taskbar-lyrics")
            .size_full()
            .on_click(|_, _, cx| show_main(cx))
            .on_mouse_up(MouseButton::Right, |event, window, cx| {
                let Some(handle) = Handle::of(window) else {
                    return;
                };
                let at = handle.on_desktop(event.position, window.scale_factor()).x;
                // The window is as high as the taskbar.
                let anchor = RECT {
                    left: at,
                    right: at,
                    ..handle.rect()
                };
                tray_menu::open(Some(anchor), cx);
            })
            .child(text.size_full());
        with_effect(content, Effect::new().opacity(whole)).into_any_element()
    }
}
