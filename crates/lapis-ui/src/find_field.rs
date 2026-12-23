use gpui::{
    App, ElementId, Entity, Focusable as _, IntoElement, MouseButton, RenderOnce, Window, div,
    prelude::*, px, transparent_black,
};
use gpui_base::input::{Input, InputState};

use crate::{
    ActiveTheme, ComponentMeta, ComponentUse, Icon, IconButton, IconName, clipboard, component_meta,
};

static META: ComponentMeta = component_meta!("FindField");

/// A small capsule-shaped field that filters the adjacent content while typing.
#[derive(IntoElement)]
pub struct FindField {
    id: ElementId,
    state: Entity<InputState>,
    usage: ComponentUse,
}

impl FindField {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, state: &Entity<InputState>) -> Self {
        Self {
            id: id.into(),
            state: state.clone(),
            usage: ComponentUse::new(&META),
        }
    }
}

impl RenderOnce for FindField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = self.state.read(cx);
        let (focus, is_empty) = (state.focus_handle(cx), state.value().is_empty());
        let is_focused = focus.is_focused(window);
        let theme = cx.theme();
        let (rest, hover) = if is_focused {
            (0.05, 0.05)
        } else {
            (0.07, 0.1)
        };
        let hover = theme.ink(hover);
        let border = if is_focused {
            theme.accent
        } else {
            transparent_black()
        };
        let cleared = self.state.clone();
        let clear = (!is_empty).then(|| {
            IconButton::new("clear", IconName::X)
                .size(px(20.))
                .icon_size(px(12.))
                .on_click(move |_, window, cx| {
                    cleared.update(cx, |state, cx| {
                        state.set_value("", window, cx);
                        state.focus_handle(cx).focus(window, cx);
                    });
                })
        });
        let field = div()
            .id(self.id)
            .w(px(168.))
            .h(px(28.))
            .pl(px(10.))
            .pr(px(4.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded_full()
            .border_1()
            .border_color(border)
            .bg(theme.ink(rest))
            .hover(move |style| style.bg(hover))
            .cursor_text()
            .text_size(theme.text_small)
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                focus.focus(window, cx);
                // Keeps a focusable ancestor from taking the focus.
                window.prevent_default();
            })
            .child(
                Icon::new(IconName::Search)
                    .size(px(13.))
                    .color(theme.text_tertiary),
            )
            .child(
                clipboard::serve(div().flex_1().min_w_0(), &self.state, cx)
                    .child(Input::new(&self.state)),
            )
            .children(clear);
        self.usage.tag(field)
    }
}
