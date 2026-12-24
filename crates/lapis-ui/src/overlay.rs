//! A large box over the whole application, which is blurred behind it. For
//! temporary views such as signing in.

use std::rc::Rc;

use gpui::{
    AnyElement, App, Backdrop, Effect, ElementId, IntoElement, MouseButton, Pixels, RenderOnce,
    SharedString, Size, Window, div, point, prelude::*, px, with_effect,
};

use crate::modal::{Handler, Shown, hold_focus, parting, shown};
use crate::{ActiveTheme, ComponentMeta, ComponentUse, component_meta, motion, window_controls};

type Escape = Rc<dyn Fn(&mut Window, &mut App) -> bool>;
type Content = Box<dyn FnOnce(&mut Window, &mut App) -> AnyElement>;

static META: ComponentMeta = component_meta!("Overlay");

/// Minimum space around the box (horizontal, vertical), both sides together.
const AROUND: (f32, f32) = (96., 112.);

/// The owner keeps the open state and closes the overlay in `on_close`. The
/// content fills the box, and has to scroll by itself if it may not fit into a
/// low window.
#[derive(IntoElement)]
pub struct Overlay {
    id: ElementId,
    open: bool,
    label: SharedString,
    size: Size<Pixels>,
    content: Option<Content>,
    on_close: Option<Handler>,
    on_escape: Option<Escape>,
    usage: ComponentUse,
}

impl Overlay {
    /// `label` is the name announced by screen readers.
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, open: bool, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            open,
            label: label.into(),
            size: gpui::size(px(880.), px(620.)),
            content: None,
            on_close: None,
            on_escape: None,
            usage: ComponentUse::new(&META),
        }
    }

    /// Size of the box; it gets smaller if the window has not enough room.
    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.size = gpui::size(px(width), px(height));
        self
    }

    /// The content of the box. Only built while the overlay is visible.
    pub fn content<E: IntoElement>(
        mut self,
        content: impl FnOnce(&mut Window, &mut App) -> E + 'static,
    ) -> Self {
        self.content = Some(Box::new(|window, cx| {
            content(window, cx).into_any_element()
        }));
        self
    }

    /// Called when the user presses Esc or clicks outside the box.
    pub fn on_close(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(handler));
        self
    }

    /// Lets something inside handle Esc first. If the handler returns `true`,
    /// the overlay stays open.
    pub fn on_escape(mut self, handler: impl Fn(&mut Window, &mut App) -> bool + 'static) -> Self {
        self.on_escape = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Overlay {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let open = self.open;
        let focus = hold_focus(&self.id, open, None, window, cx);
        let shown = shown(&self.id, open, motion::enter(), window, cx);
        // Absolute, so that it takes up no space while it is closed.
        let mut root = div().id(self.id.clone()).absolute();
        if let Some(Shown { opacity, grown }) = shown {
            let content = self.content.map(|content| content(window, cx));
            let theme = cx.theme();
            let viewport = window.viewport_size();
            let press_close = self.on_close.clone();
            let scrim = with_effect(
                div().absolute().inset_0(),
                Effect::new()
                    .backdrop(Backdrop {
                        blur: px(20.),
                        saturation: 1.2,
                        tint: theme.window.opacity(0.45),
                        ..Backdrop::default()
                    })
                    .opacity(grown),
            );
            let behind = div()
                .id("behind")
                .absolute()
                .inset_0()
                // Blocks the pointer for everything below, including scrolling.
                .occlude()
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    if let Some(close) = &press_close {
                        close(window, cx);
                    }
                })
                .child(scrim);

            let panel = div()
                .id("box")
                // Keeps presses on the box from reaching `behind`.
                .occlude()
                .relative()
                .w(self.size.width.min(viewport.width - px(AROUND.0)))
                .h(self.size.height.min(viewport.height - px(AROUND.1)))
                .flex()
                .flex_col()
                .overflow_hidden()
                .rounded(theme.radius_xl)
                .border_1()
                .border_color(theme.border_strong)
                .bg(theme.raised.opacity(0.92))
                .font(theme.font())
                .text_size(theme.text_body)
                .text_color(theme.text)
                .children(content);
            let panel = with_effect(
                div()
                    .rounded(theme.radius_xl)
                    .shadow(theme.shadow_floating())
                    .child(panel),
                Effect::new()
                    .opacity(opacity)
                    .scale(0.98 + 0.02 * grown)
                    .translate(point(px(0.), px(14. * (1. - grown)))),
            );

            // Above `behind`, so the window can still be moved and closed.
            let title_bar = window_controls::title_bar_overlay(window, cx);
            let parts = [
                Some(behind.into_any_element()),
                title_bar.map(IntoElement::into_any_element),
                Some(panel.into_any_element()),
            ];
            let parts = parts.into_iter().flatten();
            root = root.child(if open {
                let (close, escape) = (self.on_close, self.on_escape);
                gpui_base::Dialog::new(cx)
                    .focus_handle(focus)
                    .accessibility_label(self.label.clone())
                    .on_open_change(move |open, _, window, cx| {
                        let stays = |escape: &Escape| escape(window, cx);
                        if open || escape.as_ref().is_some_and(stays) {
                            return;
                        }
                        if let Some(close) = &close {
                            close(window, cx);
                        }
                    })
                    // Enter has nothing to confirm here.
                    .on_ok(|_, _, cx| {
                        cx.propagate();
                        false
                    })
                    .children(parts)
                    .into_any_element()
            } else {
                parting(parts, window)
            });
        }
        let label = self.label;
        self.usage
            .props(|| format!("open={open}"))
            .text(|| label)
            .tag(root)
    }
}
