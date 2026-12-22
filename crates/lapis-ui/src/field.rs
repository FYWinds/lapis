//! Controls that hold a value: the search field and the slider. Each renders
//! a state entity its owner creates and keeps.

use gpui::{
    App, ElementId, Entity, Focusable, IntoElement, MouseButton, RenderOnce, SharedString, Window,
    div, prelude::*, px, relative, transparent_black,
};
use gpui_base::input::InputState;
use gpui_base::slider::SliderState;
use gpui_base::{Input, InputBase, SliderIndicator, SliderThumb, SliderTrack};

use crate::{
    ActiveTheme, ComponentMeta, ComponentUse, Glass, Icon, IconName, component_meta,
    metrics::CAPSULE,
};

static SEARCH: ComponentMeta = component_meta!("SearchField");
static SLIDER: ComponentMeta = component_meta!("Slider");

/// A single-line text field with a search icon. Create the state with
/// `InputState::new(window, cx).placeholder(..)`.
#[derive(IntoElement)]
pub struct SearchField {
    id: ElementId,
    state: Entity<InputState>,
    hint: Option<SharedString>,
    glass: bool,
    usage: ComponentUse,
}

impl SearchField {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, state: &Entity<InputState>) -> Self {
        Self {
            id: id.into(),
            state: state.clone(),
            hint: None,
            glass: false,
            usage: ComponentUse::new(&SEARCH),
        }
    }

    /// A short note at the trailing edge, such as the shortcut that focuses the field.
    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = Some(hint.into());
        self
    }
}

impl SearchField {
    /// A capsule of the top bar rather than a field in a page.
    pub fn glass(mut self) -> Self {
        self.glass = true;
        self
    }
}

impl RenderOnce for SearchField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focused = self.state.read(cx).focus_handle(cx).is_focused(window);
        let theme = cx.theme();
        let accent = theme.accent;
        let state = self.state.clone();

        let field = InputBase::new(self.id)
            .flex()
            .items_center()
            .gap(px(8.))
            .relative()
            .h(px(if self.glass { CAPSULE } else { 32. }))
            .px(px(12.))
            .rounded_full()
            .when(!self.glass, |field| field.bg(theme.hover))
            .border_1()
            .border_color(transparent_black())
            .text_size(theme.text_body)
            .focused(focused)
            .styles(move |styles| styles.focused(move |style| style.border_color(accent)))
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                state.update(cx, |state, cx| state.focus(window, cx));
                // Keeps a focusable ancestor from taking the focus back.
                window.prevent_default();
            })
            .when(self.glass, |field| {
                field.child(Glass::small(px(CAPSULE / 2.)).pane(cx))
            })
            .child(
                Icon::new(IconName::Search)
                    .size(px(15.))
                    .color(theme.text_tertiary),
            )
            .child(div().flex_1().min_w_0().child(Input::new(&self.state)))
            .children(self.hint.map(|hint| {
                div()
                    .flex_none()
                    .px(px(5.))
                    .rounded(theme.radius_xs)
                    .border_1()
                    .border_color(theme.border)
                    .text_size(theme.text_caption)
                    .text_color(theme.text_tertiary)
                    .child(hint)
            }));
        self.usage.props(|| format!("focused={focused}")).tag(field)
    }
}

/// A horizontal slider. Create the state with
/// `SliderState::new().min(..).max(..).default_value(..)` and observe it to
/// re-render while it is dragged.
#[derive(IntoElement)]
pub struct Slider {
    state: Entity<SliderState>,
    usage: ComponentUse,
}

impl Slider {
    #[track_caller]
    pub fn new(state: &Entity<SliderState>) -> Self {
        Self {
            state: state.clone(),
            usage: ComponentUse::new(&SLIDER),
        }
    }
}

impl RenderOnce for Slider {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let fraction = self.state.read(cx).percentage().end;
        let theme = cx.theme();
        let rail = || div().absolute().top(px(6.)).left_0().w_full().h(px(4.));

        let slider = gpui_base::Slider::new(&self.state)
            .w_full()
            .h(px(16.))
            .child(
                SliderTrack::new(&self.state)
                    .relative()
                    .size_full()
                    .child(rail().rounded_full().bg(theme.track))
                    .child(
                        SliderIndicator::new(&self.state)
                            .absolute()
                            .top(px(6.))
                            .left_0()
                            .w_full()
                            .h(px(4.))
                            .child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .left_0()
                                    .right(relative(1. - fraction))
                                    .rounded_full()
                                    .bg(theme.accent),
                            ),
                    )
                    .child(
                        SliderThumb::new(&self.state)
                            .absolute()
                            .top(px(2.))
                            .left(relative(fraction))
                            .ml(px(-6.))
                            .size(px(12.))
                            .rounded_full()
                            .bg(theme.thumb)
                            .shadow(theme.shadow_thumb()),
                    ),
            );
        self.usage
            .props(|| format!("fraction={fraction:.2}"))
            .tag(slider)
    }
}
