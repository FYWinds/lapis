use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    App, ElementId, FontWeight, Global, Hsla, IntoElement, Pixels, RenderOnce, SharedString,
    Window, deferred, div, prelude::*, px,
};
use gpui_base::{ElementExt as _, Presence, transition};

use crate::{
    ActiveTheme, Button, ComponentMeta, ComponentUse, Icon, IconButton, IconName, Theme,
    component_meta, motion,
};

static META: ComponentMeta = component_meta!("ToastLayer");

/// How long a toast stays while the pointer is elsewhere.
const TIMEOUT: Duration = Duration::from_secs(4);
/// Toasts on screen at once; a new one beyond this pushes out the oldest.
const LIMIT: usize = 3;
/// How long a leaving toast stays mounted: a little longer than
/// `motion::exit()`, so its fade finishes first.
const LINGER: Duration = Duration::from_millis(240);
/// Paints above dialogs (10) and below popups of gpui-base (100).
const PRIORITY: usize = 50;

/// What a toast's icon says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ToastTone {
    #[default]
    Neutral,
    Success,
    Error,
}

type ActionHandler = Rc<dyn Fn(&mut Window, &mut App)>;

/// A short message that appears at the bottom of the page and leaves by
/// itself. Show it with [`toast`].
#[derive(Clone)]
pub struct Toast {
    title: SharedString,
    description: Option<SharedString>,
    icon: Option<IconName>,
    tone: ToastTone,
    action: Option<(SharedString, ActionHandler)>,
}

impl Toast {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            description: None,
            icon: None,
            tone: ToastTone::default(),
            action: None,
        }
    }

    /// A second, quieter line.
    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// Replaces the icon the tone brings; a neutral toast has none unless set.
    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Colours the icon; the surface stays neutral.
    pub fn tone(mut self, tone: ToastTone) -> Self {
        self.tone = tone;
        self
    }

    /// A button that runs `handler` and dismisses the toast.
    pub fn action(
        mut self,
        label: impl Into<SharedString>,
        handler: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.action = Some((label.into(), Rc::new(handler)));
        self
    }

    fn leading_icon(&self) -> Option<IconName> {
        self.icon.or(match self.tone {
            ToastTone::Neutral => None,
            ToastTone::Success => Some(IconName::CircleCheck),
            ToastTone::Error => Some(IconName::CircleAlert),
        })
    }

    fn icon_color(&self, theme: &Theme) -> Hsla {
        match self.tone {
            ToastTone::Neutral => theme.text_secondary,
            ToastTone::Success => theme.success,
            ToastTone::Error => theme.danger,
        }
    }
}

/// Shows `toast` at the bottom of the page.
pub fn toast(cx: &mut App, toast: Toast) {
    update(cx, |queue, now| queue.push(toast, now));
}

struct Entry<T> {
    id: u64,
    value: T,
    /// Time left before it starts leaving, counted only while not paused.
    remaining: Duration,
    left_at: Option<Instant>,
}

impl<T> Entry<T> {
    fn active(&self) -> bool {
        self.left_at.is_none()
    }
}

/// The toasts on screen and their clocks, oldest first.
struct Queue<T> {
    entries: Vec<Entry<T>>,
    next_id: u64,
    /// The toast under the pointer; while there is one, no clock runs.
    hovered: Option<u64>,
    /// When the clocks were last brought up to date.
    settled_at: Option<Instant>,
}

impl<T> Default for Queue<T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            next_id: 0,
            hovered: None,
            settled_at: None,
        }
    }
}

impl<T> Queue<T> {
    /// Counts the time since the last change against each running clock.
    fn settle(&mut self, now: Instant) {
        if let Some(then) = self.settled_at
            && self.hovered.is_none()
        {
            let elapsed = now.saturating_duration_since(then);
            for entry in self.entries.iter_mut().filter(|entry| entry.active()) {
                entry.remaining = entry.remaining.saturating_sub(elapsed);
            }
        }
        self.settled_at = Some(now);
    }

    fn push(&mut self, value: T, now: Instant) {
        self.settle(now);
        self.entries.push(Entry {
            id: self.next_id,
            value,
            remaining: TIMEOUT,
            left_at: None,
        });
        self.next_id += 1;
        let excess = self
            .entries
            .iter()
            .filter(|entry| entry.active())
            .count()
            .saturating_sub(LIMIT);
        for entry in self
            .entries
            .iter_mut()
            .filter(|entry| entry.active())
            .take(excess)
        {
            entry.left_at = Some(now);
        }
    }

    fn dismiss(&mut self, id: u64, now: Instant) {
        self.settle(now);
        if let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.id == id && entry.active())
        {
            entry.left_at = Some(now);
        }
    }

    fn hover(&mut self, id: u64, hovered: bool, now: Instant) {
        self.settle(now);
        if hovered {
            self.hovered = Some(id);
        } else if self.hovered == Some(id) {
            self.hovered = None;
        }
    }

    /// Sends off toasts whose time is up and forgets those done leaving.
    fn advance(&mut self, now: Instant) {
        self.settle(now);
        for entry in self.entries.iter_mut() {
            if entry.active() && entry.remaining.is_zero() {
                entry.left_at = Some(now);
            }
        }
        self.entries.retain(|entry| {
            entry
                .left_at
                .is_none_or(|left| now.saturating_duration_since(left) < LINGER)
        });
        if let Some(hovered) = self.hovered
            && !self.entries.iter().any(|entry| entry.id == hovered)
        {
            self.hovered = None;
        }
    }

    /// Time until the next toast should start or finish leaving.
    fn next_change(&self, now: Instant) -> Option<Duration> {
        self.entries
            .iter()
            .filter_map(|entry| match entry.left_at {
                Some(left) => Some(LINGER.saturating_sub(now.saturating_duration_since(left))),
                None => self.hovered.is_none().then_some(entry.remaining),
            })
            .min()
    }
}

#[derive(Default)]
struct Toasts {
    queue: Queue<Toast>,
    /// Bumped on every change; a timer set before the latest change does nothing.
    generation: u64,
}

impl Global for Toasts {}

/// Changes the queue, wakes up when the next toast is due, and redraws.
fn update(cx: &mut App, change: impl FnOnce(&mut Queue<Toast>, Instant)) {
    change(&mut cx.default_global::<Toasts>().queue, Instant::now());
    schedule(cx);
}

fn schedule(cx: &mut App) {
    let now = Instant::now();
    let toasts = cx.global_mut::<Toasts>();
    toasts.generation += 1;
    let generation = toasts.generation;
    if let Some(delay) = toasts.queue.next_change(now) {
        cx.spawn(async move |cx| {
            cx.background_executor().timer(delay).await;
            cx.update(|cx| {
                let toasts = cx.global_mut::<Toasts>();
                if toasts.generation == generation {
                    toasts.queue.advance(Instant::now());
                    schedule(cx);
                }
            });
        })
        .detach();
    }
    cx.refresh_windows();
}

fn key(name: &'static str, id: u64) -> ElementId {
    ElementId::NamedInteger(name.into(), id)
}

/// Where toasts appear. Mount one in a `relative` container, such as the page
/// area; toasts stack upward from its bottom centre.
#[derive(IntoElement)]
pub struct ToastLayer {
    usage: ComponentUse,
}

impl ToastLayer {
    #[track_caller]
    pub fn new() -> Self {
        Self {
            usage: ComponentUse::new(&META),
        }
    }
}

impl Default for ToastLayer {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl RenderOnce for ToastLayer {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (entries, hovered): (Vec<(u64, Toast, bool)>, _) = cx
            .try_global::<Toasts>()
            .map_or_else(Default::default, |toasts| {
                let queue = &toasts.queue;
                (
                    queue
                        .entries
                        .iter()
                        .map(|entry| (entry.id, entry.value.clone(), entry.active()))
                        .collect(),
                    queue.hovered,
                )
            });

        let slots: Vec<_> = entries
            .into_iter()
            .filter_map(|(id, toast, active)| {
                let shown = Presence::new(key("toast", id), active)
                    .transition(if active {
                        motion::enter()
                    } else {
                        motion::exit()
                    })
                    .sample(window, cx);
                if !shown.should_render() {
                    return None;
                }
                let height = window
                    .use_keyed_state(key("toast-height", id), cx, |_, _| {
                        Rc::new(Cell::new(px(0.)))
                    })
                    .read(cx)
                    .clone();
                let close = transition(
                    key("toast-close", id),
                    if hovered == Some(id) { 1. } else { 0. },
                    motion::fade(),
                    window,
                    cx,
                );
                Some(slot(id, toast, shown.progress, close, height, cx))
            })
            .collect();

        let theme = cx.theme();
        let layer = div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .justify_end()
            .items_center()
            .px(px(16.))
            .pb(px(16.))
            .font(theme.font())
            .text_size(theme.text_body)
            .text_color(theme.text)
            .children(slots);
        let count = cx
            .try_global::<Toasts>()
            .map_or(0, |toasts| toasts.queue.entries.len());
        self.usage
            .props(|| format!("toasts={count}"))
            .tag(deferred(layer).with_priority(PRIORITY))
    }
}

/// The room a toast takes in the stack. It grows with the toast's entrance
/// and shrinks with its exit, so the others slide instead of jumping; the
/// toast sits at its bottom edge.
fn slot(
    id: u64,
    toast: Toast,
    progress: f32,
    close: f32,
    height: Rc<Cell<Pixels>>,
    cx: &App,
) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let icon = toast
        .leading_icon()
        .map(|icon| Icon::new(icon).size(px(16.)).color(toast.icon_color(theme)));
    let text = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .font_weight(FontWeight::MEDIUM)
                .child(toast.title.clone()),
        )
        .children(toast.description.clone().map(|description| {
            div()
                .text_size(theme.text_small)
                .text_color(theme.text_secondary)
                .child(description)
        }));
    let action = toast.action.clone().map(|(label, handler)| {
        Button::new(key("toast-action", id), label).on_click(move |_, window, cx| {
            handler(window, cx);
            update(cx, |queue, now| queue.dismiss(id, now));
        })
    });

    let card = gpui_base::Toast::new(key("toast", id))
        // Presses and hovers stay on the toast, also over a dialog's scrim.
        .occlude()
        .on_hover(move |hovered, _, cx| {
            let hovered = *hovered;
            update(cx, |queue, now| queue.hover(id, hovered, now));
        })
        .flex()
        .items_center()
        .gap(px(10.))
        .min_w(px(240.))
        .max_w(px(420.))
        .min_h(px(48.))
        .pl(px(14.))
        .pr(px(8.))
        .py(px(8.))
        .rounded(theme.radius_lg)
        .bg(theme.floating)
        .border_1()
        .border_color(theme.border_strong)
        .shadow(theme.shadow_floating())
        .opacity(progress)
        .children(icon)
        .child(text)
        .children(action)
        .child(
            div().opacity(close).child(
                IconButton::new(key("toast-dismiss", id), IconName::X)
                    .size(px(22.))
                    .icon_size(px(12.))
                    .on_click(move |_, _, cx| update(cx, |queue, now| queue.dismiss(id, now))),
            ),
        );

    let measured = height.get();
    div()
        .relative()
        .flex_none()
        .w_full()
        .h(measured * progress)
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .pt(px(10.))
                .flex()
                .justify_center()
                .on_prepaint(move |bounds, window, _| {
                    if height.replace(bounds.size.height) != bounds.size.height {
                        window.request_animation_frame();
                    }
                })
                .child(card),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: Instant, millis: u64) -> Instant {
        start + Duration::from_millis(millis)
    }

    fn ids<T>(queue: &Queue<T>) -> Vec<(u64, bool)> {
        queue
            .entries
            .iter()
            .map(|entry| (entry.id, entry.active()))
            .collect()
    }

    #[test]
    fn a_fourth_toast_sends_off_the_oldest() {
        let start = Instant::now();
        let mut queue = Queue::default();
        for index in 0..4 {
            queue.push(index, at(start, index * 10));
        }
        assert_eq!(ids(&queue), [(0, false), (1, true), (2, true), (3, true)]);
        queue.advance(at(start, 30) + LINGER);
        assert_eq!(ids(&queue), [(1, true), (2, true), (3, true)]);
    }

    #[test]
    fn a_toast_leaves_after_its_timeout_and_unmounts_after_lingering() {
        let start = Instant::now();
        let mut queue = Queue::default();
        queue.push((), start);
        assert_eq!(queue.next_change(start), Some(TIMEOUT));
        queue.advance(start + TIMEOUT);
        assert_eq!(ids(&queue), [(0, false)]);
        assert_eq!(queue.next_change(start + TIMEOUT), Some(LINGER));
        queue.advance(start + TIMEOUT + LINGER);
        assert!(queue.entries.is_empty());
        assert_eq!(queue.next_change(start + TIMEOUT + LINGER), None);
    }

    #[test]
    fn hovering_stops_every_clock_until_the_pointer_leaves() {
        let start = Instant::now();
        let mut queue = Queue::default();
        queue.push((), start);
        queue.push((), start);
        queue.hover(1, true, at(start, 1000));
        assert_eq!(queue.next_change(at(start, 1000)), None);
        // Ten seconds under the pointer cost nothing.
        queue.advance(at(start, 11_000));
        assert_eq!(ids(&queue), [(0, true), (1, true)]);
        queue.hover(1, false, at(start, 11_000));
        assert_eq!(
            queue.next_change(at(start, 11_000)),
            Some(TIMEOUT - Duration::from_millis(1000))
        );
    }

    #[test]
    fn dismissing_a_hovered_toast_lets_the_others_run_once_it_is_gone() {
        let start = Instant::now();
        let mut queue = Queue::default();
        queue.push((), start);
        queue.push((), start);
        queue.hover(0, true, start);
        queue.dismiss(0, start);
        queue.advance(start + LINGER);
        assert_eq!(ids(&queue), [(1, true)]);
        assert_eq!(queue.next_change(start + LINGER), Some(TIMEOUT));
    }
}
