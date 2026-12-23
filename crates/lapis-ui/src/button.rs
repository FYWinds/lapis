use gpui::{
    App, ElementId, FontWeight, Hsla, IntoElement, Pixels, RenderOnce, SharedString, Window, div,
    prelude::*, px, transparent_black,
};

use crate::press::{ClickHandler, Manner, Under, manner};
use crate::{ActiveTheme, ComponentMeta, ComponentUse, Icon, IconName, Spinner, component_meta};

static BUTTON: ComponentMeta = component_meta!("Button");
static LARGE_BUTTON: ComponentMeta = component_meta!("LargeButton");
static ICON_BUTTON: ComponentMeta = component_meta!("IconButton");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ButtonVariant {
    /// A subtle background, for ordinary actions.
    #[default]
    Secondary,
    /// The main action of a view.
    Primary,
    /// No background until hovered.
    Ghost,
    /// A destructive action.
    Danger,
}

/// Background at rest, hovered and pressed, and the text color.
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

/// A push button with a text label and optional icons before and after it.
#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: SharedString,
    icon: Option<IconName>,
    icon_after: Option<IconName>,
    variant: ButtonVariant,
    selected: bool,
    small: bool,
    large: bool,
    muted: bool,
    is_round: bool,
    is_lit: bool,
    min_width: Option<Pixels>,
    manner: Manner,
    usage: ComponentUse,
}

impl Button {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            icon_after: None,
            variant: ButtonVariant::default(),
            selected: false,
            small: false,
            large: false,
            muted: false,
            is_round: false,
            is_lit: false,
            min_width: None,
            manner: Manner::default(),
            usage: ComponentUse::new(&BUTTON),
        }
    }

    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Shows an icon after the label, for buttons that lead to another view.
    pub fn icon_after(mut self, icon: IconName) -> Self {
        self.icon_after = Some(icon);
        self
    }

    pub fn variant(mut self, variant: ButtonVariant) -> Self {
        self.variant = variant;
        self
    }

    /// Marks the button as the selected one in a group.
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Less height and smaller text.
    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }

    /// More height and larger text, for pages with little other content.
    pub fn large(mut self) -> Self {
        self.large = true;
        self
    }

    /// Uses the secondary text color for the label.
    pub fn muted(mut self) -> Self {
        self.muted = true;
        self
    }

    /// Fully rounded ends.
    pub fn round(mut self) -> Self {
        self.is_round = true;
        self
    }

    /// Uses the accent color to show that the button is on.
    pub fn lit(mut self, lit: bool) -> Self {
        self.is_lit = lit;
        self
    }

    /// Whether this is the main action of its view.
    pub(crate) fn is_main(&self) -> bool {
        matches!(self.variant, ButtonVariant::Primary | ButtonVariant::Danger)
    }

    /// The click handler, or `None` while the button is disabled or locked.
    pub(crate) fn handler(&self) -> Option<ClickHandler> {
        let manner = &self.manner;
        manner.on_click.clone().filter(|_| manner.is_live())
    }

    pub fn min_width(mut self, width: Pixels) -> Self {
        self.min_width = Some(width);
        self
    }

    manner!();
}

impl RenderOnce for Button {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (background, hover, pressed, ink) = palette(self.variant, cx);
        let theme = cx.theme();
        let (accent, on_accent, radius) = (theme.accent, theme.on_accent, theme.radius_md);
        let background = if self.is_lit && self.variant == ButtonVariant::Secondary {
            theme.accent_soft
        } else {
            background
        };
        let (height, padding, text) = if self.small {
            (28., 12., theme.text_small)
        } else if self.large {
            (40., 20., theme.text_of(14.))
        } else {
            (32., 14., theme.text_body)
        };
        let radius = if self.is_round {
            px(height / 2.)
        } else if self.large {
            px(10.)
        } else {
            radius
        };

        // Round ghost buttons are placed next to other low-contrast controls.
        let quiet = self.is_round && self.variant == ButtonVariant::Ghost;
        let ink = match self.variant {
            _ if self.is_lit => accent,
            ButtonVariant::Secondary | ButtonVariant::Ghost if self.is_round => {
                theme.text_secondary
            }
            _ => ink,
        };
        let button = gpui_base::Button::new(self.id.clone())
            .flex_none()
            .h(px(height))
            .px(px(padding))
            .gap(px(if self.icon_after.is_some() { 4. } else { 7. }))
            // Matches the padding of a quiet select, which it is shown next to.
            .when(quiet && self.icon_after.is_some(), |button| {
                button.pl(px(10.)).pr(px(6.))
            })
            .when_some(self.min_width, |button, width| button.min_w(width))
            .rounded(radius)
            .text_size(text)
            .font_weight(if quiet {
                FontWeight::NORMAL
            } else {
                FontWeight::MEDIUM
            })
            .text_color(if quiet || self.muted {
                theme.text_secondary
            } else {
                ink
            })
            .bg(if self.manner.held {
                pressed
            } else {
                background
            })
            .selected(self.selected)
            .styles(move |styles| {
                styles
                    .selected(move |style| style.bg(accent).text_color(on_accent))
                    .disabled(|style| style.opacity(0.4))
            })
            .children(self.icon.map(|icon| Icon::new(icon).size(px(15.))))
            .child(self.label.clone())
            .children(
                self.icon_after
                    .map(|icon| Icon::new(icon).size(px(if quiet { 13. } else { 16. }))),
            );
        let (disabled, locked) = (self.manner.disabled, self.manner.locked.is_some());
        let under = Under::new(hover, pressed).pointing();
        let button = self
            .manner
            .apply(&self.id, button, Some(under), radius, window, cx);

        let (variant, selected, label) = (self.variant, self.selected, self.label);
        self.usage
            .props(|| {
                format!(
                    "variant={variant:?} selected={selected} disabled={disabled} locked={locked}"
                )
            })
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
    manner: Manner,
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
            manner: Manner::default(),
            usage: ComponentUse::new(&ICON_BUTTON),
        }
    }

    pub fn variant(mut self, variant: ButtonVariant) -> Self {
        self.variant = variant;
        self
    }

    /// Diameter of the button. The icon defaults to half of it.
    pub fn size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }

    pub fn icon_size(mut self, size: Pixels) -> Self {
        self.icon_size = Some(size);
        self
    }

    /// Color of the icon. The default depends on the variant.
    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    manner!();
}

impl RenderOnce for IconButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (background, hover, pressed, ink) = palette(self.variant, cx);
        let theme = cx.theme();
        let quiet = self.variant == ButtonVariant::Ghost && self.color.is_none();
        let ink = self
            .color
            .unwrap_or(if quiet { theme.text_secondary } else { ink });
        // On hover the icon switches to the primary text color.
        let lit = quiet && self.manner.is_live();
        let icon = Icon::new(self.icon)
            .size(self.icon_size.unwrap_or(self.size * 0.5))
            .color(ink)
            .when(lit, |icon| icon.hovered(GROUP, theme.text));

        let button = gpui_base::Button::new(self.id.clone())
            .group(GROUP)
            .flex_none()
            .size(self.size)
            .rounded_full()
            .bg(if self.manner.held {
                pressed
            } else {
                background
            })
            .styles(|styles| styles.disabled(|style| style.opacity(0.35)))
            .when_some(
                self.manner.tooltip.clone(),
                gpui_base::Button::accessibility_label,
            )
            .child(icon);
        let tooltip = self.manner.tooltip.clone();
        let radius = self.size / 2.;
        let under = Under::new(hover, pressed).pointing();
        let button = self
            .manner
            .apply(&self.id, button, Some(under), radius, window, cx);

        let (icon, variant) = (self.icon, self.variant);
        self.usage
            .props(|| format!("icon={icon:?} variant={variant:?}"))
            .text(|| tooltip.unwrap_or_default())
            .tag(button)
    }
}

/// Hover group that lets the icon react to the pointer being over its button.
const GROUP: &str = "lapis-icon-button";

/// A large round button with an icon, or a pill with an icon and a label. For
/// the main actions of a page.
#[derive(IntoElement)]
pub struct LargeButton {
    id: ElementId,
    icon: IconName,
    label: Option<SharedString>,
    narrow: bool,
    lit: bool,
    grown: f32,
    waits: bool,
    manner: Manner,
    usage: ComponentUse,
}

impl LargeButton {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, icon: IconName) -> Self {
        Self {
            id: id.into(),
            icon,
            label: None,
            narrow: false,
            lit: false,
            grown: 1.,
            waits: false,
            manner: Manner::default(),
            usage: ComponentUse::new(&LARGE_BUTTON),
        }
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// Reduces the horizontal padding.
    pub fn narrow(mut self, narrow: bool) -> Self {
        self.narrow = narrow;
        self
    }

    /// Uses the accent color to show that the button is on.
    pub fn lit(mut self, lit: bool) -> Self {
        self.lit = lit;
        self
    }

    /// Scale of the icon, for animating it. `1` is the normal size.
    pub fn grown(mut self, grown: f32) -> Self {
        self.grown = grown;
        self
    }

    /// Disables the button and shows a spinner instead of the icon while the
    /// requested content is loading.
    pub fn waits(mut self, waits: bool) -> Self {
        self.waits = waits;
        self.manner.disabled = waits;
        self
    }

    manner!();
}

impl RenderOnce for LargeButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (ground, ink) = if self.lit {
            (theme.accent_soft, theme.accent)
        } else {
            (theme.ink(0.07), theme.text)
        };
        let (hover, pressed) = (theme.ink(0.13), theme.ink(0.18));
        let side = if self.label.is_some() { 18. } else { 21. };
        let (before, after) = if self.narrow { (16., 14.) } else { (24., 20.) };
        let sign = if self.waits {
            Spinner::new(px(side), ink).into_any_element()
        } else {
            // Fixed-size box, so scaling the icon does not move the label.
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(side))
                .child(Icon::new(self.icon).size(px(side * self.grown)).color(ink))
                .into_any_element()
        };
        let button = gpui_base::Button::new(self.id.clone())
            .flex_none()
            .h(px(52.))
            .rounded(px(26.))
            .bg(if self.manner.held { pressed } else { ground })
            .text_size(theme.text_emphasis)
            .font_weight(FontWeight::MEDIUM)
            .text_color(ink)
            .styles(|styles| styles.disabled(|style| style.opacity(0.6)))
            .map(|button| match self.label.clone() {
                Some(label) => button
                    .gap(px(10.))
                    .pl(px(before))
                    .pr(px(after))
                    .child(label),
                None => button.w(px(52.)).when_some(
                    self.manner.tooltip.clone(),
                    gpui_base::Button::accessibility_label,
                ),
            })
            .child(sign);
        let tooltip = self.manner.tooltip.clone();
        let under = Under::new(hover, pressed).pointing();
        let button = self
            .manner
            .apply(&self.id, button, Some(under), px(26.), window, cx);
        let (icon, waits) = (self.icon, self.waits);
        self.usage
            .props(|| format!("icon={icon:?} waits={waits}"))
            .text(|| self.label.or(tooltip).unwrap_or_default())
            .tag(button)
    }
}
