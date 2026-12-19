use gpui::{
    App, ClickEvent, ElementId, IntoElement, RenderOnce, SharedString, Window, prelude::*, px,
};

use crate::{ActiveTheme, ComponentMeta, ComponentUse, component_meta};

static META: ComponentMeta = component_meta!("NavItem");

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// An entry of the sidebar that switches the page.
#[derive(IntoElement)]
pub struct NavItem {
    id: ElementId,
    label: SharedString,
    selected: bool,
    on_click: Option<ClickHandler>,
    usage: ComponentUse,
}

impl NavItem {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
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
        let (hover, active, selected_background, text) = (
            theme.surface_hover,
            theme.surface_active,
            theme.surface,
            theme.text,
        );

        let mut item = gpui_base::Button::new(self.id)
            .w_full()
            .h(px(34.))
            .px_3()
            .justify_start()
            .rounded(theme.radius_small)
            .text_size(theme.text_body)
            .text_color(if self.selected {
                text
            } else {
                theme.text_muted
            })
            .hover(move |style| style.bg(hover).text_color(text))
            .active(move |style| style.bg(active))
            .selected(self.selected)
            .styles(move |styles| styles.selected(move |style| style.bg(selected_background)))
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
