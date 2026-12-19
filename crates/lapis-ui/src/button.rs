use gpui::{
    AnyView, App, ClickEvent, ElementId, FontWeight, Hsla, IntoElement, Pixels, RenderOnce,
    SharedString, Window, div, prelude::*, px, transparent_black,
};

use crate::{ActiveTheme, ComponentMeta, ComponentUse, Icon, IconName, component_meta};

static BUTTON: ComponentMeta = component_meta!("Button");
static ICON_BUTTON: ComponentMeta = component_meta!("IconButton");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ButtonVariant {
    /// A quiet surface.
    #[default]
    Secondary,
    /// The one action a view wants taken.
    Primary,
    /// No surface until hovered.
    Ghost,
    /// An action that destroys something.
    Danger,
}

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Background at rest, hovered and pressed, and the ink on it.
fn palette(variant: ButtonVariant, cx: &App) -> (Hsla, Hsla, Hsla, Hsla) {
    let theme = cx.theme();
    match variant {
        ButtonVariant::Secondary => (theme.hover, theme.pressed, theme.border_strong, theme.text),
        ButtonVariant::Primary => (
            theme.accent,
            theme.accent_hover,
            theme.accent_pressed,
            theme.on_accent,
        ),
        ButtonVariant::Ghost => (transparent_black(), theme.hover, theme.pressed, theme.text),
        ButtonVariant::Danger => {
            let danger = theme.danger;
            let shade = |delta: f32| Hsla {
                l: (danger.l + delta).clamp(0., 1.),
                ..danger
            };
            (danger, shade(0.06), shade(-0.06), theme.on_accent)
        }
    }
}

/// A push button with a text label and an optional icon before it.
#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: SharedString,
    icon: Option<IconName>,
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
            icon: None,
            variant: ButtonVariant::default(),
            selected: false,
            disabled: false,
            on_click: None,
            usage: ComponentUse::new(&BUTTON),
        }
    }

    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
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
        let (background, hover, pressed, ink) = palette(self.variant, cx);
        let theme = cx.theme();
        let (accent, on_accent) = (theme.accent, theme.on_accent);

        let mut button = gpui_base::Button::new(self.id)
            .flex_none()
            .h(px(32.))
            .px(px(14.))
            .gap(px(7.))
            .rounded(theme.radius_md)
            .text_size(theme.text_body)
            .font_weight(FontWeight::MEDIUM)
            .text_color(ink)
            .bg(background)
            .hover(move |style| style.bg(hover))
            .active(move |style| style.bg(pressed))
            .selected(self.selected)
            .disabled(self.disabled)
            .styles(move |styles| {
                styles
                    .selected(move |style| style.bg(accent).text_color(on_accent))
                    .disabled(|style| style.opacity(0.4))
            })
            .children(self.icon.map(|icon| Icon::new(icon).size(px(15.))))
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

/// A round button that shows only an icon.
#[derive(IntoElement)]
pub struct IconButton {
    id: ElementId,
    icon: IconName,
    variant: ButtonVariant,
    size: Pixels,
    icon_size: Option<Pixels>,
    color: Option<Hsla>,
    tooltip: Option<SharedString>,
    tooltip_hidden: bool,
    disabled: bool,
    on_click: Option<ClickHandler>,
    usage: ComponentUse,
}

impl IconButton {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, icon: IconName) -> Self {
        Self {
            id: id.into(),
            icon,
            variant: ButtonVariant::Ghost,
            size: px(32.),
            icon_size: None,
            color: None,
            tooltip: None,
            tooltip_hidden: false,
            disabled: false,
            on_click: None,
            usage: ComponentUse::new(&ICON_BUTTON),
        }
    }

    pub fn variant(mut self, variant: ButtonVariant) -> Self {
        self.variant = variant;
        self
    }

    /// Diameter of the button. The icon is half of it unless set.
    pub fn size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }

    pub fn icon_size(mut self, size: Pixels) -> Self {
        self.icon_size = Some(size);
        self
    }

    /// Colour of the icon; the variant decides it otherwise.
    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    /// What the button does, shown when the pointer rests on it.
    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    /// Keeps the tooltip away, for as long as something the button opened
    /// is showing next to it.
    pub fn tooltip_hidden(mut self, hidden: bool) -> Self {
        self.tooltip_hidden = hidden;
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

impl RenderOnce for IconButton {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (background, hover, pressed, ink) = palette(self.variant, cx);
        let ink = self
            .color
            .unwrap_or(if self.variant == ButtonVariant::Ghost {
                cx.theme().text_secondary
            } else {
                ink
            });
        let icon_size = self.icon_size.unwrap_or(self.size * 0.5);

        let mut button = gpui_base::Button::new(self.id)
            .flex_none()
            .size(self.size)
            .rounded_full()
            .bg(background)
            .hover(move |style| style.bg(hover))
            .active(move |style| style.bg(pressed))
            .disabled(self.disabled)
            .styles(|styles| styles.disabled(|style| style.opacity(0.35)))
            .child(Icon::new(self.icon).size(icon_size).color(ink));
        if let Some(text) = self.tooltip.clone().filter(|_| !self.tooltip_hidden) {
            button = button.tooltip(move |_, cx| text_tooltip(text.clone(), cx));
        }
        if let Some(on_click) = self.on_click {
            button = button.on_click(on_click);
        }

        let (icon, variant, tooltip) = (self.icon, self.variant, self.tooltip);
        self.usage
            .props(|| format!("icon={icon:?} variant={variant:?}"))
            .text(|| tooltip.unwrap_or_default())
            .tag(button)
    }
}

struct TextTooltip(SharedString);

impl Render for TextTooltip {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .px(px(8.))
            .py(px(5.))
            .rounded(theme.radius_sm)
            .bg(theme.floating)
            .border_1()
            .border_color(theme.border)
            .shadow(theme.shadow_raised())
            .font(theme.font())
            .text_size(theme.text_small)
            .text_color(theme.text)
            .child(self.0.clone())
    }
}

/// A tooltip that is one line of text.
fn text_tooltip(text: SharedString, cx: &mut App) -> AnyView {
    cx.new(|_| TextTooltip(text)).into()
}
