//! A scaled-down, non-interactive picture of a whole window.

use gpui::{
    AnyElement, App, Bounds, ContentMask, Corners, Effect, Element, ElementId, Global,
    GlobalElementId, InspectorElementId, IntoElement, LayoutId, Pixels, Point, Size, Style, Window,
};

use crate::{PageRoom, inert};

/// The window size reported to the content of a [`Miniature`].
#[derive(Default)]
struct Shown(Option<Size<Pixels>>);

impl Global for Shown {}

/// Size of the window. Inside a [`Miniature`], the size of the window it
/// depicts.
pub fn window_size(window: &Window, cx: &App) -> Size<Pixels> {
    let shown = cx.try_global::<Shown>().and_then(|shown| shown.0);
    shown.unwrap_or_else(|| window.viewport_size())
}

/// Lays out its child as if it filled a window of the given size, and draws it
/// scaled down. It does not react to the pointer or the keyboard, and screen
/// readers ignore it.
///
/// Anything that covers the whole window belongs to the real one, so menus,
/// toasts and tooltips do not open from inside.
pub struct Miniature {
    child: AnyElement,
    size: Size<Pixels>,
    width: Pixels,
    radius: Pixels,
    /// Swapped with the [`PageRoom`] of the page outside while drawing.
    room: PageRoom,
}

impl Miniature {
    /// Lays out `child` in `size` and draws it `width` wide.
    pub fn new(child: impl IntoElement, size: Size<Pixels>, width: Pixels) -> Self {
        Self {
            child: child.into_any_element(),
            size,
            width,
            radius: Pixels::ZERO,
            room: PageRoom::default(),
        }
    }

    /// Radius of the corners, at the drawn size.
    pub fn radius(mut self, radius: Pixels) -> Self {
        self.radius = radius;
        self
    }

    fn scale(&self) -> f32 {
        self.width / self.size.width
    }

    /// The child is laid out at the origin of the window, where pages expect to
    /// be. This effect scales it down and moves it to `to`.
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
