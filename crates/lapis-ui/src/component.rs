//! Identity of components, for the development pick tool.
//!
//! Every component declares a [`ComponentMeta`] and wraps what it renders with
//! [`ComponentUse::tag`]. With the `devtools` feature each tagged component
//! records where it painted, so a picked region can be traced to the component
//! that produced it, where that component is defined and where it was used.
//! Without the feature all of this compiles to nothing.

/// What a component is called and where it is defined.
pub struct ComponentMeta {
    pub name: &'static str,
    pub file: &'static str,
    pub line: u32,
    pub column: u32,
}

/// A [`ComponentMeta`] pointing at the place of the macro call.
#[macro_export]
macro_rules! component_meta {
    ($name:literal) => {
        $crate::ComponentMeta {
            name: $name,
            file: file!(),
            line: line!(),
            column: column!(),
        }
    };
}

#[cfg(not(feature = "devtools"))]
mod disabled {
    use super::ComponentMeta;
    use gpui::{IntoElement, SharedString};

    /// One use of a component. Does nothing without the `devtools` feature.
    pub struct ComponentUse;

    impl ComponentUse {
        #[inline(always)]
        pub fn new(_meta: &'static ComponentMeta) -> Self {
            Self
        }

        #[inline(always)]
        pub fn props(self, _props: impl FnOnce() -> String) -> Self {
            self
        }

        #[inline(always)]
        pub fn text(self, _text: impl FnOnce() -> SharedString) -> Self {
            self
        }

        #[inline(always)]
        pub fn tag<E: IntoElement>(self, element: E) -> E {
            element
        }
    }
}

#[cfg(not(feature = "devtools"))]
pub use disabled::ComponentUse;

#[cfg(feature = "devtools")]
mod enabled {
    use super::ComponentMeta;
    use gpui::{
        AnyElement, App, Bounds, Element, ElementId, Global, GlobalElementId, InspectorElementId,
        IntoElement, LayoutId, Pixels, SharedString, Window, WindowId, px,
    };
    use std::collections::HashMap;
    use std::panic::Location;

    /// One use of a component: which component, where it was constructed, and
    /// what it was given.
    #[derive(Clone)]
    pub struct ComponentUse {
        pub meta: &'static ComponentMeta,
        pub used: &'static Location<'static>,
        /// Structural properties, such as an index or a variant.
        pub props: Option<SharedString>,
        /// Text the component displays. May be data from a server.
        pub text: Option<SharedString>,
    }

    impl ComponentUse {
        /// Records the caller as the place of use; call it from a
        /// `#[track_caller]` constructor to record the constructor's caller.
        #[track_caller]
        pub fn new(meta: &'static ComponentMeta) -> Self {
            Self {
                meta,
                used: Location::caller(),
                props: None,
                text: None,
            }
        }

        pub fn props(mut self, props: impl FnOnce() -> String) -> Self {
            self.props = Some(props().into());
            self
        }

        pub fn text(mut self, text: impl FnOnce() -> SharedString) -> Self {
            self.text = Some(text());
            self
        }

        /// Wraps the element this use renders.
        pub fn tag(self, element: impl IntoElement) -> ComponentTag {
            ComponentTag {
                usage: self,
                child: element.into_any_element(),
            }
        }
    }

    /// A component as painted in the last frame of a window.
    pub struct TaggedComponent {
        pub usage: ComponentUse,
        pub bounds: Bounds<Pixels>,
        /// Index of the enclosing tagged component in the same frame.
        pub parent: Option<usize>,
    }

    #[derive(Default)]
    struct WindowFrame {
        components: Vec<TaggedComponent>,
        /// Indices of the components being prepainted, outermost first.
        open: Vec<usize>,
    }

    /// The tagged components of the last frame of each window.
    #[derive(Default)]
    pub struct ComponentFrame {
        windows: HashMap<WindowId, WindowFrame>,
    }

    impl Global for ComponentFrame {}

    impl ComponentFrame {
        /// Forgets the previous frame of `window`. The root view of a window
        /// calls this at the start of its render; the root is rendered before
        /// anything is prepainted.
        pub fn begin(window: &Window, cx: &mut App) {
            let frame = cx
                .default_global::<Self>()
                .windows
                .entry(window.window_handle().window_id())
                .or_default();
            frame.components.clear();
            frame.open.clear();
        }

        pub fn components(&self, window: WindowId) -> &[TaggedComponent] {
            self.windows
                .get(&window)
                .map_or(&[], |frame| &frame.components)
        }

        /// The components `target` lies in, innermost first.
        pub fn chain(&self, window: WindowId, target: Bounds<Pixels>) -> Vec<&TaggedComponent> {
            chain(self.components(window), target)
        }
    }

    pub(super) fn chain(
        components: &[TaggedComponent],
        target: Bounds<Pixels>,
    ) -> Vec<&TaggedComponent> {
        // Layout rounds to device pixels; allow for it.
        let slack = px(0.5);
        let encloses = |outer: &Bounds<Pixels>| {
            outer.left() <= target.left() + slack
                && outer.top() <= target.top() + slack
                && outer.right() >= target.right() - slack
                && outer.bottom() >= target.bottom() - slack
        };
        let depth = |mut index: usize| {
            let mut depth = 0;
            while let Some(parent) = components[index].parent {
                depth += 1;
                index = parent;
            }
            depth
        };
        // A region larger than every component around it (a page background)
        // belongs to the component under its centre.
        let center = target.center();
        let innermost = (0..components.len())
            .filter(|&index| encloses(&components[index].bounds))
            .max_by_key(|&index| (depth(index), index))
            .or_else(|| {
                (0..components.len())
                    .filter(|&index| components[index].bounds.contains(&center))
                    .max_by_key(|&index| (depth(index), index))
            });
        let mut chain = Vec::new();
        let mut next = innermost;
        while let Some(index) = next {
            chain.push(&components[index]);
            next = components[index].parent;
        }
        chain
    }

    /// Element that records where a component painted. It adds no layout node:
    /// its bounds are the bounds of what it wraps.
    pub struct ComponentTag {
        usage: ComponentUse,
        child: AnyElement,
    }

    impl Element for ComponentTag {
        type RequestLayoutState = ();
        type PrepaintState = ();

        fn id(&self) -> Option<ElementId> {
            None
        }

        fn source_location(&self) -> Option<&'static Location<'static>> {
            None
        }

        fn request_layout(
            &mut self,
            _id: Option<&GlobalElementId>,
            _inspector_id: Option<&InspectorElementId>,
            window: &mut Window,
            cx: &mut App,
        ) -> (LayoutId, ()) {
            (self.child.request_layout(window, cx), ())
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
            let window_id = window.window_handle().window_id();
            {
                let frame = cx
                    .default_global::<ComponentFrame>()
                    .windows
                    .entry(window_id)
                    .or_default();
                let parent = frame.open.last().copied();
                frame.open.push(frame.components.len());
                frame.components.push(TaggedComponent {
                    usage: self.usage.clone(),
                    bounds,
                    parent,
                });
            }
            self.child.prepaint(window, cx);
            if let Some(frame) = cx
                .default_global::<ComponentFrame>()
                .windows
                .get_mut(&window_id)
            {
                frame.open.pop();
            }
        }

        fn paint(
            &mut self,
            _id: Option<&GlobalElementId>,
            _inspector_id: Option<&InspectorElementId>,
            _bounds: Bounds<Pixels>,
            _request_layout: &mut (),
            _prepaint: &mut (),
            window: &mut Window,
            cx: &mut App,
        ) {
            self.child.paint(window, cx);
        }
    }
}

#[cfg(feature = "devtools")]
pub use enabled::{ComponentFrame, ComponentTag, ComponentUse, TaggedComponent};

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use super::enabled::{ComponentUse, TaggedComponent, chain};
    use super::*;
    use gpui::{Bounds, Pixels, point, px, size};

    static SHELL: ComponentMeta = component_meta!("Shell");
    static LIST: ComponentMeta = component_meta!("List");
    static ROW: ComponentMeta = component_meta!("Row");

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    fn tagged(
        meta: &'static ComponentMeta,
        bounds: Bounds<Pixels>,
        parent: Option<usize>,
    ) -> TaggedComponent {
        TaggedComponent {
            usage: ComponentUse::new(meta),
            bounds,
            parent,
        }
    }

    fn frame() -> Vec<TaggedComponent> {
        vec![
            tagged(&SHELL, rect(0., 0., 1000., 700.), None),
            tagged(&LIST, rect(220., 100., 780., 600.), Some(0)),
            tagged(&ROW, rect(220., 100., 780., 40.), Some(1)),
            tagged(&ROW, rect(220., 140., 780., 40.), Some(1)),
        ]
    }

    fn names(chain: Vec<&TaggedComponent>) -> Vec<&'static str> {
        chain.into_iter().map(|c| c.usage.meta.name).collect()
    }

    #[test]
    fn a_region_inside_a_row_belongs_to_that_row_then_its_parents() {
        let frame = frame();
        let found = chain(&frame, rect(260., 150., 300., 20.));
        assert_eq!(found[0].bounds, rect(220., 140., 780., 40.));
        assert_eq!(names(found), ["Row", "List", "Shell"]);
    }

    #[test]
    fn a_region_spanning_rows_belongs_to_the_list() {
        let frame = frame();
        assert_eq!(
            names(chain(&frame, rect(220., 100., 780., 80.))),
            ["List", "Shell"]
        );
    }

    #[test]
    fn a_region_off_by_a_rounding_step_still_belongs_to_the_row() {
        let frame = frame();
        assert_eq!(
            names(chain(&frame, rect(219.6, 99.7, 780.6, 40.5))),
            ["Row", "List", "Shell"]
        );
    }

    #[test]
    fn a_region_larger_than_everything_goes_by_its_centre() {
        let frame = frame();
        // Centre (500, 400) is inside the list but in no row.
        assert_eq!(
            names(chain(&frame, rect(-10., -10., 1020., 820.))),
            ["List", "Shell"]
        );
        assert!(chain(&frame, rect(2000., 2000., 10., 10.)).is_empty());
    }
}
