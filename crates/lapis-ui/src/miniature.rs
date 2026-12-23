//! A whole window, drawn small and only to look at.

use gpui::{
    AnyElement, App, Bounds, ContentMask, Corners, Effect, Element, ElementId, Global,
    GlobalElementId, InspectorElementId, IntoElement, LayoutId, Pixels, Point, Size, Style, Window,
};

use crate::{PageRoom, inert};

/// The size of what stands for the window.
#[derive(Default)]
struct Shown(Option<Size<Pixels>>);

impl Global for Shown {}

/// How large the window is, for what fills it: inside of a [`Miniature`] that is
/// the one that is drawn small.
pub fn window_size(window: &Window, cx: &App) -> Size<Pixels> {
    let shown = cx.try_global::<Shown>().and_then(|shown| shown.0);
    shown.unwrap_or_else(|| window.viewport_size())
}

/// Lays something out as if it filled a window of some size, and draws all of
/// it as wide as there is room. The pointer, the keys and screen readers do not
/// find it.
///
/// Whatever covers a window belongs to what is outside, so that menus, toasts
/// and tooltips do not open from there.
pub struct Miniature {
    child: AnyElement,
    size: Size<Pixels>,
    width: Pixels,
    radius: Pixels,
    /// Changes places with that of the page outside.
    room: PageRoom,
}

impl Miniature {
    /// `child` is laid out in `size`, and drawn `width` wide.
    pub fn new(child: impl IntoElement, size: Size<Pixels>, width: Pixels) -> Self {
        Self {
            child: child.into_any_element(),
            size,
            width,
            radius: Pixels::ZERO,
            room: PageRoom::default(),
        }
    }

    /// Of its corners, as they are drawn.
    pub fn radius(mut self, radius: Pixels) -> Self {
        self.radius = radius;
        self
    }

    fn scale(&self) -> f32 {
        self.width / self.size.width
    }

    /// It is laid out at the corner of the window, where a page knows its
    /// places to be, and brought to `to` by this.
    fn effect(&self, to: Point<Pixels>) -> Effect {
        Effect::new()
            .origin(Pixels::ZERO, Pixels::ZERO)
            .scale(self.scale())
            .translate(to)
            .clip(Corners::all(self.radius / self.scale()))
    }

    fn within<R>(
        &mut self,
        window: &mut Window,
        cx: &mut App,
        work: impl FnOnce(&mut Self, &mut Window, &mut App) -> R,
    ) -> R {
        let all = Bounds::new(Point::default(), self.size);
        let size = cx.default_global::<Shown>().0.replace(self.size);
        let seen = inert::see(Some(all), cx);
        std::mem::swap(cx.default_global::<PageRoom>(), &mut self.room);
        let result = window.with_inert(|window| work(self, window, cx));
        std::mem::swap(cx.default_global::<PageRoom>(), &mut self.room);
        inert::see(seen, cx);
        cx.default_global::<Shown>().0 = size;
        result
    }
}

impl Element for Miniature {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style = Style {
            flex_shrink: 0.,
            size: self.size.map(|side| (side * self.scale()).into()),
            ..Style::default()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let effect = self.effect(bounds.origin);
        self.within(window, cx, |this, window, cx| {
            let all = Bounds::new(Point::default(), this.size);
            window.prepaint_effect(all, &effect, |window| {
                let mask = ContentMask { bounds: all };
                window.with_content_mask(Some(mask), |window| {
                    let size = this.size.map(Into::into);
                    this.child.prepaint_as_root(all.origin, size, window, cx);
                });
            });
        });
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        _prepaint: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let effect = self.effect(bounds.origin);
        self.within(window, cx, |this, window, cx| {
            let all = Bounds::new(Point::default(), this.size);
            window.paint_effect(all, &effect, |window| this.child.paint(window, cx));
        });
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use gpui::{
        Context, InteractiveElement, Modifiers, MouseButton, ParentElement, Render, Styled,
        TestAppContext, canvas, div, point, px, size,
    };

    use super::*;
    use crate::seen;

    /// What a page inside of it is told: where it is, the window and what can be
    /// seen of that.
    type Told = (Bounds<Pixels>, Size<Pixels>, Bounds<Pixels>);

    struct Outside {
        told: Rc<RefCell<Vec<Told>>>,
        pressed: Rc<RefCell<usize>>,
    }

    impl Render for Outside {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let (told, pressed) = (self.told.clone(), self.pressed.clone());
            let page = div()
                .size_full()
                .on_mouse_down(MouseButton::Left, move |_, _, _| *pressed.borrow_mut() += 1)
                .child(
                    canvas(
                        move |bounds, window, cx| {
                            let told_now = (bounds, window_size(window, cx), seen(window, cx));
                            told.borrow_mut().push(told_now);
                        },
                        |_, (), _, _| {},
                    )
                    .size_full(),
                );
            let small = Miniature::new(page, size(px(1000.), px(500.)), px(100.));
            div().size_full().pl(px(30.)).pt(px(20.)).child(small)
        }
    }

    #[gpui::test]
    fn a_page_has_a_window_of_its_own_and_is_out_of_reach(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, _| Outside {
            told: Rc::default(),
            pressed: Rc::default(),
        });
        cx.simulate_resize(size(px(200.), px(100.)));
        cx.simulate_click(point(px(40.), px(30.)), Modifiers::default());
        let (told, pressed) = view.update(cx, |this, _| (this.told.take(), this.pressed.take()));
        let all = Bounds::new(Point::default(), size(px(1000.), px(500.)));
        assert_eq!(told.last(), Some(&(all, all.size, all)));
        assert_eq!(pressed, 0);
        let outside = cx.update(|window, cx| window_size(window, cx));
        assert_eq!(outside, size(px(200.), px(100.)));
    }
}
