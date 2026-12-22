use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Effect, IntoElement, LinearMask, MaskStop, Pixels, RenderOnce, Window,
    canvas, div, point, prelude::*, px, with_effect,
};

/// Fades what it holds out towards its lower end, instead of cutting it off
/// there. It fills its parent.
#[derive(IntoElement)]
pub struct FadingEnd {
    length: Pixels,
    child: AnyElement,
}

impl FadingEnd {
    pub fn new(length: Pixels, child: impl IntoElement) -> Self {
        Self {
            length,
            child: child.into_any_element(),
        }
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
                        // A redraw asked for while drawing is dropped.
                        window.on_next_frame(|window, _| window.refresh());
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        );
        let end = height.get();
        let mask = LinearMask::new(
            point(px(0.), end - self.length),
            point(px(0.), end),
            &[
                MaskStop {
                    offset: 0.,
                    alpha: 1.,
                },
                MaskStop {
                    offset: 1.,
                    alpha: 0.,
                },
            ],
        );
        with_effect(content, Effect::new().mask(mask))
    }
}
