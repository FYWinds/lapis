use std::rc::Rc;

use gpui::{
    AnyElement, App, Effect, ElementId, IntoElement, ParentElement, RenderOnce, SharedString,
    Window, div, prelude::*, px, with_effect,
};

use crate::modal::{Handler, hold_focus, parting};
use crate::{ActiveTheme, ComponentMeta, ComponentUse, component_meta, window_controls};

static META: ComponentMeta = component_meta!("Takeover");

/// Content that takes over the whole window for a while. The rest of the
/// application is hidden and receives no keys; only the window buttons stay.
///
/// Mount it outside the element that handles the application's keys. The owner
/// animates it in and out, and sets `open` to `false` for the last frames of
/// the exit, so that the focus returns to where it was.
#[derive(IntoElement)]
pub struct Takeover {
    id: ElementId,
    open: bool,
    label: SharedString,
    opacity: f32,
    children: Vec<AnyElement>,
    on_escape: Option<Handler>,
    usage: ComponentUse,
}

impl Takeover {
    /// `label` is the name announced by screen readers.
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, open: bool, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            open,
            label: label.into(),
            opacity: 1.,
            children: Vec::new(),
            on_escape: None,
            usage: ComponentUse::new(&META),
        }
    }

    pub fn opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity;
        self
    }

    pub fn on_escape(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_escape = Some(Rc::new(handler));
        self
    }
}

impl ParentElement for Takeover {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Takeover {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let open = self.open;
        let focus = hold_focus(&self.id, open, None, window, cx);
        let bar = window_controls::title_bar_parts(window, cx);
        let (drag, controls) = bar.unzip();
        let theme = cx.theme();
        let whole = div()
            .id("whole")
            .absolute()
            .inset_0()
            .overflow_hidden()
            .font(theme.font())
            .text_size(theme.text_body)
            .text_color(theme.text)
            .occlude()
            // Children in the title bar have to be above the area that moves
            // the window.
            .children(drag)
            .children(self.children)
            .children(
                controls.map(|controls| div().absolute().top(px(0.)).right(px(0.)).child(controls)),
            );
        let whole = div()
            .absolute()
            .inset_0()
            // The window may end within a pixel, and the parent of this element
            // is shifted by the remainder.
            .child(div().absolute().inset(px(-1.)).bg(theme.window))
            .child(whole);
        let whole = if self.opacity < 1. {
            with_effect(whole, Effect::new().opacity(self.opacity)).into_any_element()
        } else {
            whole.into_any_element()
        };
        let escape = self.on_escape;
        let modal = if open {
            gpui_base::Dialog::new(cx)
                .focus_handle(focus)
                .accessibility_label(self.label.clone())
                .on_open_change(move |open, _, window, cx| {
                    if let (false, Some(escape)) = (open, &escape) {
                        escape(window, cx);
                    }
                })
                // Enter has nothing to confirm here.
                .on_ok(|_, _, cx| {
                    cx.propagate();
                    false
                })
                .child(whole)
                .into_any_element()
        } else {
            parting([whole.into_any_element()], window)
        };
        let label = self.label;
        self.usage
            .props(|| format!("open={open}"))
            .text(|| label)
            .tag(div().id(self.id).absolute().child(modal))
    }
}
