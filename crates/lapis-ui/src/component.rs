//! Component metadata for the development pick tool.
//!
//! Every component declares a [`ComponentMeta`] and wraps its output with
//! [`ComponentUse::tag`]. With the `devtools` feature, each tagged component
//! records where it was painted, so a picked region can be traced back to its
//! component, the component's definition and the place it was used. Without the
//! feature all of this compiles to nothing.

/// A component's name and where it is defined.
pub struct ComponentMeta {
    pub name: &'static str,
    pub file: &'static str,
    pub line: u32,
    pub column: u32,
}

/// Creates a [`ComponentMeta`] that points at the macro call.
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
    /// its properties.
    #[derive(Clone)]
    pub struct ComponentUse {
        pub meta: &'static ComponentMeta,
        pub used: &'static Location<'static>,
        /// Structural properties, such as an index or a variant.
        pub props: Option<SharedString>,
        /// The text the component displays. May be data from a server.
        pub text: Option<SharedString>,
    }

    impl ComponentUse {
        /// Records the caller as the place of use. Call it from a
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

        /// Wraps the element that this component renders.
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
        /// Clears the previous frame of `window`. The window's root view calls
        /// this at the start of its render, which happens before anything is
        /// prepainted.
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

        /// The components that contain `target`, innermost first.
        pub fn chain(&self, window: WindowId, target: Bounds<Pixels>) -> Vec<&TaggedComponent> {
            chain(self.components(window), target)
        }
    }

    pub(super) fn chain(
        components: &[TaggedComponent],
        target: Bounds<Pixels>,
    ) -> Vec<&TaggedComponent> {
        // Allow for layout rounding to device pixels.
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
        // A region larger than every component (a page background) belongs to
        // the component at its center.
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

    /// Element that records where a component was painted. It adds no layout
    /// node: its bounds are those of its child.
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

        fn inspector_kind(&self) -> Option<&'static str> {
            Some(self.usage.meta.name)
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
