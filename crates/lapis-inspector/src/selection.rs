use gpui::{
    App, Bounds, DivInspectorState, InspectorElementId, Pixels, Size, StyleRefinement, Window,
};

/// An element that is selected in the inspector.
pub struct Selection {
    pub id: InspectorElementId,
    /// Available one frame after the element was selected.
    pub drawn: Option<Drawn>,
}

/// An element as it was drawn last.
pub struct Drawn {
    pub bounds: Bounds<Pixels>,
    /// Size of everything inside the element.
    pub content_size: Size<Pixels>,
    pub style: Box<StyleRefinement>,
}

impl Selection {
    pub(crate) fn new(id: InspectorElementId) -> Self {
        Self { id, drawn: None }
    }

    /// Stores how the element with this ID was drawn.
    pub(crate) fn draw(&mut self, id: &InspectorElementId, state: &DivInspectorState) {
        if self.id == *id {
            self.drawn = Some(Drawn {
                bounds: state.bounds,
                content_size: state.content_size,
                style: state.base_style.clone(),
            });
        }
    }

    /// Where the element was created, as `file:line:column`.
    pub fn source(&self) -> String {
        let source = self.id.path.source_location;
        let file = source.file().replace('\\', "/");
        format!("{file}:{}:{}", source.line(), source.column())
    }
}

/// Changes the style of the selected element until another one is selected.
pub(crate) fn restyle(
    change: impl FnOnce(&mut StyleRefinement),
    window: &mut Window,
    cx: &mut App,
) {
    let Some(id) = crate::selection(cx).map(|selection| selection.id.clone()) else {
        return;
    };
    window.with_inspector_state(Some(&id), cx, |state: &mut Option<DivInspectorState>, _| {
        if let Some(state) = state {
            change(&mut state.base_style);
        }
    });
    window.refresh();
}

/// Undoes all changes to the style of the selected element.
pub(crate) fn restore_style(window: &mut Window, cx: &mut App) {
    if let Some(inspector) = window.inspector() {
        inspector.update(cx, |inspector, _| inspector.reset_active_element(window));
    }
}
