use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Effect, IntoElement, LinearMask, Pixels, RenderOnce, Window, canvas,
    div, mask_stop, point, prelude::*, px, with_effect,
};

/// Fades its child out towards the bottom edge instead of clipping it there. It
/// fills its parent.
#[derive(IntoElement)]
pub struct FadingEnd {
    length: Pixels,
    /// Where the fade at the top starts, and where the child is fully visible.
    start: Option<(Pixels, Pixels)>,
    child: AnyElement,
}

impl FadingEnd {
    pub fn new(length: Pixels, child: impl IntoElement) -> Self {
        Self {
            length,
            start: None,
            child: child.into_any_element(),
        }
    }

    /// Also fades the top edge. The fade is `length` high and starts `covered`
    /// below the top, where something else covers the content.
    pub fn start(mut self, covered: Pixels, length: Pixels) -> Self {
        self.start = Some((covered, covered + length));
        self
    }
}

impl RenderOnce for FadingEnd {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let height = window
            .use_keyed_state("fading-end", cx, |_, _| Rc::new(Cell::new(px(0.))))
            .read(cx)
            .clone();
        let measured = height.clone();
        let content = div().size_full().child(self.child).child(
            canvas(
                move |bounds: Bounds<Pixels>, window, _| {
                    if measured.replace(bounds.size.height) != bounds.size.height {
                        // Refresh requests made while drawing are dropped.
                        window.on_next_frame(|window, _| window.refresh());
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        );
        let end = height.get();
        let from = point(px(0.), px(0.));
        let to = point(px(0.), end);
        let at = |y: Pixels| (y / end.max(px(1.))).clamp(0., 1.);
        let fades = at(end - self.length);
        let mask = match self.start {
            None => LinearMask::new(from, to, &[mask_stop(fades, 1.), mask_stop(1., 0.)]),
            Some((covered, shown)) => LinearMask::new(
                from,
                to,
                &[
                    mask_stop(at(covered), 0.),
                    mask_stop(at(shown).min(fades), 1.),
                    mask_stop(fades, 1.),
                    mask_stop(1., 0.),
                ],
            ),
        };
        with_effect(content, Effect::new().mask(mask))
    }
}
