use gpui::{
    App, ClickEvent, ElementId, IntoElement, RenderOnce, SharedString, Window, prelude::*, px,
};

use crate::{ActiveTheme, ComponentMeta, ComponentUse, component_meta};

static META: ComponentMeta = component_meta!("Button");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ButtonVariant {
    /// A neutral surface.
    #[default]
    Secondary,
    /// The one action a view wants taken.
    Primary,
    /// No surface until hovered.
    Ghost,
}

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// A push button with a text label.
#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: SharedString,
    variant: ButtonVariant,
    selected: bool,
    disabled: bool,
    on_click: Option<ClickHandler>,
    usage: ComponentUse,
}

impl Button {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            variant: ButtonVariant::default(),
            selected: false,
            disabled: false,
            on_click: None,
            usage: ComponentUse::new(&META),
        }
    }

    pub fn variant(mut self, variant: ButtonVariant) -> Self {
        self.variant = variant;
        self
    }

    /// Marks the button as the chosen one of a group.
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for Button {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (background, hover, active, text) = match self.variant {
            // One step above `surface`, so the button reads on a card as well as on the background.
            ButtonVariant::Secondary => (
                theme.surface_hover,
                theme.surface_active,
                theme.surface_active,
                theme.text,
            ),
            ButtonVariant::Primary => (
                theme.accent,
                theme.accent_hover,
                theme.accent,
                theme.accent_text,
            ),
            ButtonVariant::Ghost => (
                gpui::transparent_black(),
                theme.surface_hover,
                theme.surface_active,
                theme.text,
            ),
        };
        let (accent, accent_text) = (theme.accent, theme.accent_text);

        let mut button = gpui_base::Button::new(self.id)
            .flex_none()
            .h(px(30.))
            .px_3()
            .rounded(theme.radius_small)
            .text_size(px(13.))
            .text_color(text)
            .bg(background)
            .hover(move |style| style.bg(hover))
            .active(move |style| style.bg(active))
            .selected(self.selected)
            .disabled(self.disabled)
            .styles(move |styles| {
                styles
                    .selected(move |style| style.bg(accent).text_color(accent_text))
                    .disabled(|style| style.opacity(0.45))
            })
            .child(self.label.clone());
        if let Some(on_click) = self.on_click {
            button = button.on_click(on_click);
        }

        let (variant, selected, disabled, label) =
            (self.variant, self.selected, self.disabled, self.label);
        self.usage
            .props(|| format!("variant={variant:?} selected={selected} disabled={disabled}"))
            .text(|| label)
            .tag(button)
    }
}
