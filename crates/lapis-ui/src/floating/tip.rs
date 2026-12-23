//! Tooltips.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, ElementId, GlobalElementId, IntoElement, Pixels, Point, SharedString,
    Size, Task, Window, div, prelude::*, px,
};
use gpui_base::Easing;

use super::layer::Growing;
use super::place::{Anchoring, FloatRoom, Side};
use super::trigger::measured;
use super::{FADE, GROW, floats, is_anything_open, redraw, shown_in};
use crate::{ActiveTheme, Glass, Wording, motion};

/// How long the pointer must rest on a control before its tooltip appears.
const TIP_DELAY: Duration = Duration::from_millis(520);
/// How long a tooltip with the result of a click stays visible.
const TIP_FLASH: Duration = Duration::from_millis(1300);

enum TipState {
    /// Waiting for the pointer to rest long enough. Dropping the task cancels it.
    Waiting(#[expect(dead_code, reason = "only held to be dropped")] Task<()>),
    Shown(Instant),
    Leaving(Instant),
}

pub(super) struct Tip {
    owner: (ElementId, Point<Pixels>),
    /// The element's path, which tells it from others with the same id. Known
    /// once it has been drawn under the pointer.
    path: Option<GlobalElementId>,
    anchor: Bounds<Pixels>,
    text: Wording,
    state: TipState,
    /// Whether it is only shown while the pointer rests on the anchor.
    rests: bool,
    /// Distinguishes the timers of consecutive tooltips.
    number: usize,
}

impl Tip {
    /// Whether the pointer, now at `position`, has left the control.
    pub fn is_left(&self, position: Point<Pixels>) -> bool {
        self.rests && !self.anchor.contains(&position)
    }
}

/// Changes the tooltip after `delay`, unless another one has replaced it.
fn later(
    number: usize,
    delay: Duration,
    window: &Window,
    cx: &mut App,
    change: impl FnOnce(&mut Tip) + 'static,
) -> Task<()> {
    window.spawn(cx, async move |cx| {
        cx.background_executor().timer(delay).await;
        let _ = cx.update(|window, cx| {
            let tip = floats(window, cx).tip.as_mut();
            if let Some(tip) = tip.filter(|tip| tip.number == number) {
                change(tip);
                redraw(window, cx);
            }
        });
    })
}

/// Call when the pointer enters or leaves a control with a tooltip.
pub(crate) fn hover_tip(
    id: &ElementId,
    anchor: Bounds<Pixels>,
    text: &Wording,
    hovered: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let owner = (id.clone(), anchor.origin);
    if !hovered {
        if floats(window, cx)
            .tip
            .as_ref()
            .is_some_and(|tip| tip.owner == owner)
        {
            hide_tip(window, cx);
        }
        return;
    }
    // A tooltip would cover the open menu or panel.
    if is_anything_open(window, cx) {
        return;
    }
    let number = next_number(window, cx);
    let task = later(number, TIP_DELAY, window, cx, |tip| {
        tip.state = TipState::Shown(Instant::now());
    });
    let floats = floats(window, cx);
    let under = floats.under.as_ref();
    let path = under.filter(|(path, at)| path.last() == Some(id) && *at == anchor);
    let path = path.map(|(path, _)| path.clone());
    floats.tip = Some(Tip {
        owner,
        path,
        anchor,
        text: text.clone(),
        state: TipState::Waiting(task),
        rests: true,
        number,
    });
}

fn next_number(window: &Window, cx: &mut App) -> usize {
    let floats = floats(window, cx);
    floats.tips += 1;
    floats.tips
}

/// Shows a tooltip immediately at a point the user is selecting, such as a time
/// on the progress rim. It stays until [`hide_tip`] is called.
pub fn point_tip(
    id: &ElementId,
    at: Point<Pixels>,
    text: SharedString,
    window: &mut Window,
    cx: &mut App,
) {
    let anchor = Bounds::new(at, Size::default());
    show_tip(id, anchor, text.into(), window, cx);
}

fn show_tip(
    id: &ElementId,
    anchor: Bounds<Pixels>,
    text: Wording,
    window: &mut Window,
    cx: &mut App,
) -> usize {
    let number = next_number(window, cx);
    let floats = floats(window, cx);
    // If a tooltip is already visible, only its content changes.
    let since = match &floats.tip {
        Some(Tip {
            state: TipState::Shown(since),
            ..
        }) => *since,
        _ => Instant::now(),
    };
    floats.tip = Some(Tip {
        owner: (id.clone(), anchor.origin),
        path: None,
        anchor,
        text,
        state: TipState::Shown(since),
        rests: false,
        number,
    });
    redraw(window, cx);
    number
}

/// Briefly shows the result of a click on the control at `anchor`.
pub(crate) fn flash_tip(
    id: &ElementId,
    anchor: Bounds<Pixels>,
    text: impl Into<Wording>,
    window: &mut Window,
    cx: &mut App,
) {
    let number = show_tip(id, anchor, text.into(), window, cx);
    later(number, TIP_FLASH, window, cx, |tip| {
        tip.state = TipState::Leaving(Instant::now());
    })
    .detach();
}

/// Keeps a tooltip attached to its control, now at `at`, when the control
/// moves, for example while a page is loading. This happens without mouse
/// events, so it also checks whether the control is still under the pointer.
/// Call while drawing the control.
pub(super) fn follow_tip(id: &ElementId, at: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let is_about = |tip: &Tip| tip.rests && tip.owner.0 == *id;
    let is_under = at.contains(&window.mouse_position());
    let tip = shown_in(window, cx).and_then(|floats| floats.tip.as_ref());
    if !is_under && !tip.is_some_and(is_about) {
        return;
    }
    let path = window.with_global_id(id.clone(), |path, _| path.clone());
    let floats = floats(window, cx);
    if is_under {
        floats.under = Some((path.clone(), at));
    }
    let Some(tip) = floats.tip.as_mut().filter(|tip| is_about(tip)) else {
        return;
    };
    // Other elements may have the same id.
    if tip.path.as_ref().map_or(!is_under, |own| *own != path) {
        return;
    }
    tip.path = Some(path);
    if !is_under {
        window.defer(cx, hide_tip);
    } else if tip.anchor != at {
        tip.owner.1 = at.origin;
        tip.anchor = at;
        window.defer(cx, redraw);
    }
}

/// Hides the tooltip of a control if its text has changed.
pub(crate) fn correct_tip(
    id: &ElementId,
    at: Bounds<Pixels>,
    text: &Wording,
    window: &mut Window,
    cx: &mut App,
) {
    let tip = shown_in(window, cx).and_then(|floats| floats.tip.as_ref());
    let is_wrong = tip.is_some_and(|tip| {
        tip.rests && tip.owner.0 == *id && tip.owner.1 == at.origin && tip.text != *text
    });
    if is_wrong {
        window.defer(cx, hide_tip);
    }
}

/// Hides the tooltip. Call it when a control disappears under the pointer.
pub fn hide_tip(window: &mut Window, cx: &mut App) {
    let tip = &mut floats(window, cx).tip;
    match tip.as_mut().map(|tip| &mut tip.state) {
        Some(TipState::Waiting(_)) => *tip = None,
        Some(state @ TipState::Shown(_)) => {
            *state = TipState::Leaving(Instant::now());
            redraw(window, cx);
        }
        Some(TipState::Leaving(_)) | None => {}
    }
}

/// Hides the tooltip on scrolling, because its control has moved away from the
/// pointer or is about to.
pub(crate) fn scrolled(window: &mut Window, cx: &mut App) {
    let tip = shown_in(window, cx).and_then(|floats| floats.tip.as_ref());
    if tip.is_some_and(|tip| !matches!(tip.state, TipState::Leaving(_))) {
        window.defer(cx, hide_tip);
    }
}

pub(super) fn draw_tip(
    room: Option<&FloatRoom>,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let tip = shown_in(window, cx)?.tip.as_ref()?;
    let (opacity, scale) = match tip.state {
        TipState::Waiting(_) => return None,
        TipState::Shown(since) => {
            let grown = motion::since(since, GROW, motion::EMPHASIZED_OUT, window, cx);
            let faded = motion::since(since, FADE, Easing::EaseOut, window, cx);
            (faded, 0.8 + 0.2 * grown)
        }
        TipState::Leaving(since) => {
            let gone = motion::since(since, FADE, Easing::EaseOut, window, cx);
            if gone >= 1. {
                floats(window, cx).tip = None;
                return None;
            }
            (1. - gone, 1. - 0.2 * gone)
        }
    };
    let tip = shown_in(window, cx)?.tip.as_ref()?;
    let theme = cx.theme();
    let words = div()
        .debug_selector(|| "tip".into())
        .px(px(9.))
        .py(px(5.))
        .font(theme.font())
        .text_size(theme.text_small)
        .text_color(theme.text)
        .whitespace_nowrap()
        .child(tip.text.clone());
    let above = Side {
        above: true,
        clear: None,
    };
    let anchoring = Anchoring::beside(tip.anchor, &above);
    let glass = Glass::small(theme.radius_md);
    let bubble = Growing::new(words, anchoring, glass, room, theme, (opacity, scale));
    Some(bubble.into_any_element())
}

/// Shows messages at a control, such as the effect of a key press or the reason
/// why nothing happened. Buttons accept one directly; use [`Self::wrap`] for
/// other elements.
#[derive(Clone, Default)]
pub struct TipAnchor(Rc<Cell<Bounds<Pixels>>>);

impl TipAnchor {
    pub fn new() -> Self {
        Self::default()
    }

    /// Wraps `child` and records its bounds.
    pub fn wrap(&self, child: impl IntoElement) -> impl IntoElement {
        measured(child, self.0.clone())
    }

    /// Briefly shows `text` above the control, without a delay.
    pub fn flash(&self, text: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
        flash_tip(&"tip-anchor".into(), self.0.get(), text, window, cx);
    }

    pub(crate) fn bounds(&self) -> Bounds<Pixels> {
        self.0.get()
    }

    pub(crate) fn cell(&self) -> Rc<Cell<Bounds<Pixels>>> {
        self.0.clone()
    }
}
