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
use crate::{ActiveTheme, Glass, motion};

/// The pointer rests this long on a control before its tooltip shows.
const TIP_DELAY: Duration = Duration::from_millis(520);
/// How long a tooltip stays that says what a click just did.
const TIP_FLASH: Duration = Duration::from_millis(1300);

enum TipState {
    /// Until the pointer has rested long enough. Dropping the task cancels it.
    Waiting(#[expect(dead_code, reason = "dropping it is all")] Task<()>),
    Shown(Instant),
    Leaving(Instant),
}

pub(super) struct Tip {
    owner: (ElementId, Point<Pixels>),
    /// Which of those with that name it is, once it was drawn under the pointer.
    path: Option<GlobalElementId>,
    anchor: Bounds<Pixels>,
    text: SharedString,
    state: TipState,
    /// There for as long as the pointer rests on the anchor.
    rests: bool,
    /// Tells the timers of one tooltip from those of the next.
    number: usize,
}

impl Tip {
    /// Whether the pointer, now at `position`, has left what it is about.
    pub fn is_left(&self, position: Point<Pixels>) -> bool {
        self.rests && !self.anchor.contains(&position)
    }
}

/// Changes the tooltip after a while, unless another one has taken its place.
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

/// The pointer came to rest on a control with a tooltip, or left it.
pub(crate) fn hover_tip(
    id: &ElementId,
    anchor: Bounds<Pixels>,
    text: &SharedString,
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
    // A tooltip would lie over what is open.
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

/// Where what a tooltip is about is, unless that is on its way out.
#[cfg(test)]
pub(super) fn anchor(window: &Window, cx: &App) -> Option<Bounds<Pixels>> {
    let tip = shown_in(window, cx)?.tip.as_ref()?;
    (!matches!(tip.state, TipState::Leaving(_))).then_some(tip.anchor)
}

/// What is said in this window.
#[cfg(test)]
pub(crate) fn tip_text(window: &Window, cx: &App) -> Option<SharedString> {
    shown_in(window, cx)?
        .tip
        .as_ref()
        .map(|tip| tip.text.clone())
}

/// Shows a tooltip at once: at a point the pointer is choosing, such as a time
/// on the progress rim, until [`hide_tip`].
pub fn point_tip(
    id: &ElementId,
    at: Point<Pixels>,
    text: SharedString,
    window: &mut Window,
    cx: &mut App,
) {
    let anchor = Bounds::new(at, Size::default());
    show_tip(id, anchor, text, window, cx);
}

fn show_tip(
    id: &ElementId,
    anchor: Bounds<Pixels>,
    text: SharedString,
    window: &mut Window,
    cx: &mut App,
) -> usize {
    let number = next_number(window, cx);
    let floats = floats(window, cx);
    // One that is already up changes in place.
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

/// Says what a click on the control at `anchor` just did, for a moment.
pub(crate) fn flash_tip(
    id: &ElementId,
    anchor: Bounds<Pixels>,
    text: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut App,
) {
    let number = show_tip(id, anchor, text.into(), window, cx);
    later(number, TIP_FLASH, window, cx, |tip| {
        tip.state = TipState::Leaving(Instant::now());
    })
    .detach();
}

/// Has a tooltip stay with its control, now at `at`, when that moves, as it
/// does on a page that is still coming. No pointer has to move for that, so
/// nobody else tells when the control has left it. Asked while drawing it.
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
    // Others may have the same name.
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

/// Takes back what is said about a control that has something else to say now.
pub(crate) fn correct_tip(
    id: &ElementId,
    at: Bounds<Pixels>,
    text: &SharedString,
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

/// Takes a tooltip away whose control goes without the pointer leaving it.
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

/// What a tip was about has moved from under the pointer, or a moment later
/// will have.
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

/// A control that says something about itself where it stands: what a key just
/// did to it, or why nothing happened. Buttons take one; put anything else
/// into [`Self::wrap`].
#[derive(Clone, Default)]
pub struct TipAnchor(Rc<Cell<Bounds<Pixels>>>);

impl TipAnchor {
    pub fn new() -> Self {
        Self::default()
    }

    /// `child`, remembering where it is.
    pub fn wrap(&self, child: impl IntoElement) -> impl IntoElement {
        measured(child, self.0.clone())
    }

    /// Says `text` above the control at once, for a moment.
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
