use gpui::{App, ElementId, IntoElement, RenderOnce, SharedString, Window, div, prelude::*, px};
use gpui_base::{CheckboxState, transition};

use crate::focus::{PRESSED, focus_of, focus_ring};
use crate::{ActiveTheme, ComponentMeta, ComponentUse, Icon, IconName, component_meta, motion};

static META: ComponentMeta = component_meta!("Checkbox");

/// Hover group of the box and its label, so hovering either highlights the box.
const GROUP: &str = "lapis-checkbox";

type ChangeHandler = Box<dyn Fn(bool, &mut Window, &mut App) + 'static>;

/// A checkbox with an optional label that toggles it too. The owner holds the
/// value and passes it back in.
#[derive(IntoElement)]
pub struct Checkbox {
    id: ElementId,
    checked: bool,
    indeterminate: bool,
    disabled: bool,
    label: Option<SharedString>,
    on_change: Option<ChangeHandler>,
    usage: ComponentUse,
}

impl Checkbox {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, checked: bool) -> Self {
        Self {
            id: id.into(),
            checked,
            indeterminate: false,
            disabled: false,
            label: None,
            on_change: None,
            usage: ComponentUse::new(&META),
        }
    }

    /// Shows a dash instead of the tick, for when only some of the items the
    /// box represents are selected. Clicking it checks the box.
    pub fn indeterminate(mut self, indeterminate: bool) -> Self {
        self.indeterminate = indeterminate;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// Called with the new value when the user toggles the box.
    pub fn on_change(mut self, handler: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for Checkbox {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = if self.indeterminate {
            CheckboxState::Indeterminate
        } else if self.checked {
            CheckboxState::Checked
        } else {
            CheckboxState::Unchecked
        };
        let on = state != CheckboxState::Unchecked;

        // The mark keeps its shape while it fades out after unchecking.
        let mark = window.use_keyed_state((self.id.clone(), "mark"), cx, |_, _| IconName::Check);
        if on {
            let shown = if self.indeterminate {
                IconName::Minus
            } else {
                IconName::Check
            };
            mark.update(cx, |mark, _| *mark = shown);
        }
        let mark = *mark.read(cx);
        let focus = focus_of(&self.id, window, cx);
        let ring = focus_ring(&focus, px(5.), window, cx).filter(|_| !self.disabled);
        let fill = transition(
            (self.id.clone(), "fill"),
            if on { 1. } else { 0. },
            motion::fade(),
            window,
            cx,
        );

        let theme = cx.theme();
        let (accent, accent_hover) = (theme.accent, theme.accent_hover);
        let lit = theme.text_tertiary.opacity(1. - fill);
        let disabled = self.disabled;
        let indicator = div()
            .relative()
            .flex_none()
            .size(px(17.))
            .rounded(px(5.))
            .border(px(1.5))
            .border_color(theme.track.opacity(1. - fill))
            .when(!disabled, |indicator| {
                indicator.group_hover(GROUP, move |style| style.border_color(lit))
            })
            .children(ring.map(|ring| {
                // `inset` is measured from inside the border.
                ring.inset(px(-4.5))
            }))
            .child(
                // Covers the border, so a checked box is one solid square.
                div()
                    .absolute()
                    .top(px(-1.5))
                    .left(px(-1.5))
                    .size(px(17.))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(accent.opacity(fill))
                    .when(!disabled, |layer| {
                        layer.group_hover(GROUP, move |style| style.bg(accent_hover.opacity(fill)))
                    })
                    .child(
                        Icon::new(mark)
                            .size(px(12.))
                            .color(theme.on_accent.opacity(fill)),
                    ),
            );

        let label = self.label.clone();
        let mut checkbox = gpui_base::Checkbox::new(self.id)
            .state(state)
            .disabled(disabled)
            .track_focus(&focus)
            .key_context(PRESSED)
            .group(GROUP)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(9.))
            .text_size(theme.text_body)
            .text_color(theme.text)
            .when(!disabled, |checkbox| checkbox.cursor_pointer())
            .styles(|styles| styles.disabled(|style| style.opacity(0.4)))
            .child(indicator)
            .children(label.clone());
        if let Some(on_change) = self.on_change {
            checkbox = checkbox.on_change(move |next, _, window, cx| {
                on_change(next == CheckboxState::Checked, window, cx)
            });
        }

        self.usage
            .props(|| format!("state={state:?} disabled={disabled}"))
            .text(|| label.unwrap_or_default())
            .tag(checkbox)
    }
}
