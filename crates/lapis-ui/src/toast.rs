use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    App, ElementId, FontWeight, Global, Hsla, IntoElement, Pixels, RenderOnce, SharedString,
    Window, deferred, div, prelude::*, px, with_effect,
};
use gpui_base::{ElementExt as _, Presence, spring};

use crate::focus::{PRESSED, focus_of, focus_ring};
use crate::inert::inert;
use crate::{
    ActiveTheme, ComponentMeta, ComponentUse, Glass, Icon, IconName, PageRoom, Theme,
    component_meta, metrics::BAR_ROOM, motion,
};

static META: ComponentMeta = component_meta!("ToastLayer");

/// How long a toast stays, and how long one that offers something to do.
const TIMEOUT: Duration = Duration::from_millis(3200);
const ACTION_TIMEOUT: Duration = Duration::from_millis(5000);
/// Toasts on screen at once; a new one beyond this pushes out the oldest.
const LIMIT: usize = 3;
/// How long a leaving toast stays mounted: a little longer than it fades and
/// the others take its place.
const LINGER: Duration = Duration::from_millis(240);
/// Paints above dialogs (10) and below popups of gpui-base (100).
const PRIORITY: usize = 50;
/// Where the lowest one stands over the player bar, and how much further up
/// while the bar for several rows is there.
const LIFT: f32 = 20.;
const BATCH_LIFT: f32 = 48.;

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

    /// What it is about, quieter, after the message.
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

/// A toast that can be changed or taken back before its time.
#[derive(Debug, Clone, Copy)]
pub struct ShownToast(u64);

impl ShownToast {
    /// For when what it says turned out wrong.
    pub fn withdraw(self, cx: &mut App) {
        update(cx, |queue, now| queue.dismiss(self.0, now));
    }

    /// Says something else in its place, and has it stay from now on. `false`
    /// if it is gone already.
    pub fn replace(self, toast: Toast, cx: &mut App) -> bool {
        let mut is_there = false;
        update(cx, |queue, now| {
            is_there = queue.replace(self.0, toast, now);
        });
        is_there
    }
}

/// Shows `toast` at the bottom of the page.
pub fn toast(cx: &mut App, toast: Toast) {
    show_toast(cx, toast);
}

/// The same, for something that may still fail.
pub fn show_toast(cx: &mut App, toast: Toast) -> ShownToast {
    let stay = if toast.action.is_some() {
        ACTION_TIMEOUT
    } else {
        TIMEOUT
    };
    let mut id = 0;
    update(cx, |queue, now| id = queue.push(toast, stay, now));
    ShownToast(id)
}

/// Whether any message is on screen.
pub(crate) fn has_toasts(cx: &App) -> bool {
    cx.try_global::<Toasts>()
        .is_some_and(|toasts| toasts.queue.entries.iter().any(Entry::active))
}

struct Entry<T> {
    id: u64,
    value: T,
    /// How long it stays when nobody looks at it.
    stay: Duration,
    /// When it starts leaving. `None` while the pointer is on it.
    due: Option<Instant>,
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
}

impl<T> Default for Queue<T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            next_id: 0,
        }
    }
}

impl<T> Queue<T> {
    fn push(&mut self, value: T, stay: Duration, now: Instant) -> u64 {
        let id = self.next_id;
        self.entries.push(Entry {
            id,
            value,
            stay,
            due: Some(now + stay),
            left_at: None,
        });
        self.next_id += 1;
        let active = || self.entries.iter().filter(|entry| entry.active()).count();
        let excess = active().saturating_sub(LIMIT);
        for entry in self
            .entries
            .iter_mut()
            .filter(|entry| entry.active())
            .take(excess)
        {
            entry.left_at = Some(now);
        }
        id
    }

    fn active_mut(&mut self, id: u64) -> Option<&mut Entry<T>> {
        self.entries
            .iter_mut()
            .find(|entry| entry.id == id && entry.active())
    }

    fn dismiss(&mut self, id: u64, now: Instant) {
        if let Some(entry) = self.active_mut(id) {
            entry.left_at = Some(now);
        }
    }

    fn replace(&mut self, id: u64, value: T, now: Instant) -> bool {
        let Some(entry) = self.active_mut(id) else {
            return false;
        };
        entry.value = value;
        // Not while the pointer is on it.
        entry.due = entry.due.map(|_| now + entry.stay);
        true
    }

    /// Its time starts again when the pointer leaves.
    fn hover(&mut self, id: u64, hovered: bool, now: Instant) {
        if let Some(entry) = self.active_mut(id) {
            entry.due = (!hovered).then(|| now + entry.stay);
        }
    }

    /// Sends off toasts whose time is up and forgets those done leaving.
    fn advance(&mut self, now: Instant) {
        for entry in &mut self.entries {
            if entry.active() && entry.due.is_some_and(|due| due <= now) {
                entry.left_at = Some(now);
            }
        }
        self.entries
            .retain(|entry| entry.left_at.is_none_or(|left| now < left + LINGER));
    }

    /// Time until the next toast should start or finish leaving.
    fn next_change(&self, now: Instant) -> Option<Duration> {
        self.entries
            .iter()
            .filter_map(|entry| entry.left_at.map(|left| left + LINGER).or(entry.due))
            .min()
            .map(|at| at.saturating_duration_since(now))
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

/// Where toasts appear. Mount one in the `relative` root of the window; toasts
/// stack upward from above the player bar.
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

/// How far a toast is there.
struct Stage {
    active: bool,
    /// Its opacity, and how much room it has.
    shown: f32,
    /// How much of the way up it has come.
    risen: f32,
}

impl RenderOnce for ToastLayer {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let batch = if PageRoom::get(cx).batch {
            BATCH_LIFT
        } else {
            0.
        };
        let batch = spring("toast-lift", batch, motion::quick(), window, cx);
        let entries: Vec<(u64, Toast, bool)> = cx
            .try_global::<Toasts>()
            .into_iter()
            .flat_map(|toasts| &toasts.queue.entries)
            .map(|entry| (entry.id, entry.value.clone(), entry.active()))
            .collect();
        let count = entries.len();

        let slots: Vec<_> = entries
            .into_iter()
            .filter_map(|(id, toast, active)| {
                let shown = Presence::new(key("toast", id), active)
                    .transition(if active {
                        motion::enter()
                    } else {
                        motion::fade()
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
                let stage = Stage {
                    active,
                    shown: shown.progress,
                    risen: if active { shown.progress } else { 1. },
                };
                Some(slot(id, toast, stage, height, window, cx))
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
            .pb(px(BAR_ROOM + LIFT + batch))
            .font(theme.font())
            .text_size(theme.text_body)
            .text_color(theme.text)
            .children(slots);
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
    stage: Stage,
    height: Rc<Cell<Pixels>>,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let action = toast.action.clone().map(|(label, handler)| {
        let focus = focus_of(&key("toast-action", id), window, cx);
        let ring = focus_ring(&focus, px(13.), window, cx);
        let theme = cx.theme();
        let hover = theme.hover;
        div()
            .id(key("toast-action", id))
            .relative()
            .track_focus(&focus.tab_stop(true))
            .key_context(PRESSED)
            .flex_none()
            .h(px(26.))
            .px(px(10.))
            .mr(px(-10.))
            .flex()
            .items_center()
            .rounded(px(13.))
            .cursor_pointer()
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.accent)
            .hover(move |style| style.bg(hover))
            .on_click(move |_, window, cx| {
                handler(window, cx);
                update(cx, |queue, now| queue.dismiss(id, now));
            })
            .child(label)
            .children(ring)
    });
    let theme = cx.theme();
    let icon = toast
        .leading_icon()
        .map(|icon| Icon::new(icon).size(px(16.)).color(toast.icon_color(theme)));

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
        .max_w(px(520.))
        .min_h(px(38.))
        .px(px(16.))
        .children(icon)
        .child(div().min_w_0().truncate().child(toast.title.clone()))
        .children(toast.description.clone().map(|description| {
            div()
                .min_w_0()
                .truncate()
                .text_color(theme.text_secondary)
                .child(description)
        }))
        .children(action);
    let glass = Glass::small(px(19.)).backing(0.35);
    let scale = if stage.active {
        1.
    } else {
        0.96 + 0.04 * stage.shown
    };
    // Still, it is drawn like the rest of the window, which reads better.
    let card = if stage.shown < 1. {
        with_effect(card, glass.effect(theme).opacity(stage.shown).scale(scale)).into_any_element()
    } else {
        div()
            .relative()
            .child(glass.pane(cx))
            .child(card.relative())
            .into_any_element()
    };

    let measured = height.get();
    div()
        .relative()
        .flex_none()
        .w_full()
        .h(measured * stage.shown)
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(-14. * (1. - stage.risen)))
                .pt(px(8.))
                .flex()
                .justify_center()
                .on_prepaint(move |bounds, window, _| {
                    if height.replace(bounds.size.height) != bounds.size.height {
                        window.request_animation_frame();
                    }
                })
                .child(inert(card, !stage.active)),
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
            queue.push(index, TIMEOUT, at(start, index * 10));
        }
        assert_eq!(ids(&queue), [(0, false), (1, true), (2, true), (3, true)]);
        queue.advance(at(start, 30) + LINGER);
        assert_eq!(ids(&queue), [(1, true), (2, true), (3, true)]);
    }

    #[test]
    fn a_toast_leaves_after_its_time_and_unmounts_after_lingering() {
        let start = Instant::now();
        let mut queue = Queue::default();
        queue.push((), TIMEOUT, start);
        assert_eq!(queue.next_change(start), Some(TIMEOUT));
        queue.advance(start + TIMEOUT);
        assert_eq!(ids(&queue), [(0, false)]);
        assert_eq!(queue.next_change(start + TIMEOUT), Some(LINGER));
        queue.advance(start + TIMEOUT + LINGER);
        assert!(queue.entries.is_empty());
        assert_eq!(queue.next_change(start + TIMEOUT + LINGER), None);
    }

    #[test]
    fn the_one_under_the_pointer_stays_and_starts_again_afterwards() {
        let start = Instant::now();
        let mut queue = Queue::default();
        queue.push((), TIMEOUT, start);
        queue.push((), ACTION_TIMEOUT, start);
        queue.hover(1, true, at(start, 1000));
        queue.advance(at(start, 11_000));
        assert_eq!(ids(&queue), [(0, false), (1, true)]);
        queue.advance(at(start, 12_000));
        assert_eq!(queue.next_change(at(start, 12_000)), None);
        queue.hover(1, false, at(start, 12_000));
        assert_eq!(queue.next_change(at(start, 12_000)), Some(ACTION_TIMEOUT));
    }

    #[test]
    fn one_that_is_replaced_stays_from_then_on_unless_it_has_left() {
        let start = Instant::now();
        let mut queue = Queue::default();
        let id = queue.push("before", TIMEOUT, start);
        assert!(queue.replace(id, "after", at(start, 3000)));
        assert_eq!(queue.entries[0].value, "after");
        assert_eq!(queue.next_change(at(start, 3000)), Some(TIMEOUT));

        queue.advance(at(start, 3000) + TIMEOUT);
        assert!(!queue.replace(id, "late", at(start, 3000) + TIMEOUT));
        assert_eq!(ids(&queue), [(0, false)]);
    }
}
