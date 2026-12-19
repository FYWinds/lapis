use gpui::{
    App, ClickEvent, ElementId, FontWeight, IntoElement, RenderOnce, SharedString, Window,
    prelude::*, px,
};

use crate::{ActiveTheme, ComponentMeta, ComponentUse, Icon, IconName, component_meta};

static META: ComponentMeta = component_meta!("NavItem");

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// An entry of the sidebar that switches the page.
#[derive(IntoElement)]
pub struct NavItem {
    id: ElementId,
    icon: IconName,
    label: SharedString,
    selected: bool,
    on_click: Option<ClickHandler>,
    usage: ComponentUse,
}

impl NavItem {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, icon: IconName, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            icon,
            label: label.into(),
            selected: false,
            on_click: None,
            usage: ComponentUse::new(&META),
        }
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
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

impl RenderOnce for NavItem {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let selected_background = theme.accent_soft;
        // A selected item keeps its tint under the pointer.
        let (hover, pressed) = if self.selected {
            (selected_background, theme.accent.opacity(0.22))
        } else {
            (theme.hover, theme.pressed)
        };
        let icon_color = if self.selected {
            theme.accent
        } else {
            theme.text_secondary
        };

        let mut item = gpui_base::Button::new(self.id)
            .w_full()
            .h(px(36.))
            .px(px(10.))
            .gap(px(10.))
            .justify_start()
            .rounded(theme.radius_md)
            .text_size(theme.text_body)
            .text_color(if self.selected {
                theme.text
            } else {
                theme.text_secondary
            })
            .when(self.selected, |item| item.font_weight(FontWeight::MEDIUM))
            .hover(move |style| style.bg(hover))
            .active(move |style| style.bg(pressed))
            .selected(self.selected)
            .styles(move |styles| styles.selected(move |style| style.bg(selected_background)))
            .child(Icon::new(self.icon).size(px(17.)).color(icon_color))
            .child(self.label.clone());
        if let Some(on_click) = self.on_click {
            item = item.on_click(on_click);
        }

        let (selected, label) = (self.selected, self.label);
        self.usage
            .props(|| format!("selected={selected}"))
            .text(|| label)
            .tag(item)
    }
}
