use gpui::{App, ElementId, IntoElement, RenderOnce, SharedString, Window, prelude::*, px};

use crate::press::{Manner, Under, manner};
use crate::{ActiveTheme, ComponentMeta, ComponentUse, Icon, IconName, component_meta};

static META: ComponentMeta = component_meta!("CapsuleButton");

/// One of the things a floating bar of glass offers to do.
#[derive(IntoElement)]
pub struct CapsuleButton {
    id: ElementId,
    icon: IconName,
    label: SharedString,
    is_short: bool,
    is_danger: bool,
    manner: Manner,
    usage: ComponentUse,
}

impl CapsuleButton {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, icon: IconName, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            icon,
            label: label.into(),
            is_short: false,
            is_danger: false,
            manner: Manner::default(),
            usage: ComponentUse::new(&META),
        }
    }

    /// Only the icon; the label is said when the pointer rests on it.
    pub fn short(mut self, short: bool) -> Self {
        self.is_short = short;
        self
    }

    pub fn danger(mut self) -> Self {
        self.is_danger = true;
        self
    }

    manner!();
}

impl RenderOnce for CapsuleButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let ink = if self.is_danger {
            theme.danger
        } else {
            theme.text
        };
        let mut manner = self.manner;
        if self.is_short {
            manner.tooltip = Some(self.label.clone());
        }
        let radius = px(16.);
        let button = gpui_base::Button::new(self.id.clone())
            .flex_none()
            .h(px(32.))
            .px(px(10.))
            .gap(px(6.))
            .rounded(radius)
            .text_size(theme.text_body)
            .text_color(ink)
            .whitespace_nowrap()
            .accessibility_label(self.label.clone())
            .styles(|styles| styles.disabled(|style| style.opacity(0.4)))
            .child(Icon::new(self.icon).size(px(15.)).color(ink))
            .children((!self.is_short).then(|| self.label.clone()));
        let under = Under::new(theme.pressed, theme.pressed).pointing();
        let button = manner.apply(&self.id, button, Some(under), radius, window, cx);
        let label = self.label;
        self.usage.text(|| label).tag(button)
    }
}
