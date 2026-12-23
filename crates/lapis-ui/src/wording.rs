//! Texts from outside the interface, with the script that decides how their
//! ideographs are drawn.

use std::panic::Location;

use gpui::{
    App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, LayoutId, Pixels,
    SharedString, Styled, TextLayout, TextStyleRefinement, Window,
};
use lapis_text::Script;

use crate::Theme;

/// A text and its script. It can be used wherever a plain text can, and is
/// measured and drawn in the same font.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Wording {
    text: SharedString,
    script: Script,
}

impl Wording {
    pub fn new(text: impl Into<SharedString>, script: Script) -> Self {
        Self {
            text: text.into(),
            script,
        }
    }

    pub fn text(&self) -> &SharedString {
        &self.text
    }

    pub fn script(&self) -> Script {
        self.script
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }
}

impl<T: Into<SharedString>> From<T> for Wording {
    fn from(text: T) -> Self {
        Self::new(text, Script::default())
    }
}

/// Sets the script for an element whose texts do not have one themselves.
pub trait Scripted: Styled {
    fn script(mut self, script: Script) -> Self {
        if script != Script::Usual {
            self.text_style().font_fallbacks = Some(Theme::fallbacks(script));
        }
        self
    }
}

impl<T: Styled> Scripted for T {}

impl Element for Wording {
    type RequestLayoutState = TextLayout;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, TextLayout) {
        let style = (self.script != Script::Usual).then(|| TextStyleRefinement {
            font_fallbacks: Some(Theme::fallbacks(self.script)),
            ..TextStyleRefinement::default()
        });
        // The font is only needed for layout; the later phases draw the lines.
        window.with_text_style(style, |window| {
            self.text.request_layout(id, inspector_id, window, cx)
        })
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut TextLayout,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.text
            .prepaint(id, inspector_id, bounds, layout, window, cx);
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut TextLayout,
        prepaint: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.text
            .paint(id, inspector_id, bounds, layout, prepaint, window, cx);
    }
}
