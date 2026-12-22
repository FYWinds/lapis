use gpui::{
    App, ClickEvent, ElementId, FontWeight, IntoElement, RenderOnce, SharedString, Window, div,
    prelude::*, px,
};

use crate::focus::{PRESSED, focus_of, focus_ring};
use crate::{ActiveTheme, ComponentMeta, ComponentUse, Icon, IconName, component_meta};

static META: ComponentMeta = component_meta!("NavItem");

/// Items do not nest, so one name serves every item.
const GROUP: &str = "nav-item";

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// An entry of the sidebar that switches the page.
///
/// Stack items without a gap: each one is a pixel taller on both sides than
/// its highlight, so the pointer is never between two items while the
/// highlights still stand apart.
#[derive(IntoElement)]
pub struct NavItem {
    id: ElementId,
    icon: IconName,
    label: SharedString,
    selected: bool,
    held: bool,
    height: f32,
    on_click: Option<ClickHandler>,
    usage: ComponentUse,
}

impl NavItem {
    /// Height of an item, the pixel above and below its highlight included.
    pub const HEIGHT: f32 = 38.;

    #[track_caller]
    pub fn new(id: impl Into<ElementId>, icon: IconName, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            icon,
            label: label.into(),
            selected: false,
            held: false,
            height: Self::HEIGHT,
            on_click: None,
            usage: ComponentUse::new(&META),
        }
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Looks pressed, while its menu is open.
    pub fn held(mut self, held: bool) -> Self {
        self.held = held;
        self
    }

    /// For a window with little height.
    pub fn low(mut self, low: bool) -> Self {
        self.height = if low { 34. } else { Self::HEIGHT };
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
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = focus_of(&self.id, window, cx);
        let ring = focus_ring(&focus, cx.theme().radius_md, window, cx);
        let theme = cx.theme();
        // A selected item keeps its tint under the pointer.
        let (rest, hover, pressed) = if self.selected {
            (
                Some(theme.accent_soft),
                theme.accent_soft,
                theme.accent.opacity(0.22),
            )
        } else {
            (
                self.held.then_some(theme.pressed),
                theme.hover,
                theme.pressed,
            )
        };

        let highlight = div()
            .id("highlight")
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(10.))
            .rounded(theme.radius_md)
            .when_some(rest, |highlight, color| highlight.bg(color))
            .group_hover(GROUP, move |style| style.bg(hover))
            .group_active(GROUP, move |style| style.bg(pressed))
            .child(Icon::new(self.icon).size(px(17.)).color(if self.selected {
                theme.accent
            } else {
                theme.text_secondary
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(self.label.clone()),
            )
            // On its edge: there is no room around an item where it would show.
            .children(ring.map(|ring| ring.inset_0().rounded(theme.radius_md)));

        let mut item = gpui_base::Button::new(self.id)
            .track_focus(&focus)
            .key_context(PRESSED)
            .group(GROUP)
            .w_full()
            .h(px(self.height))
            .py(px(1.))
            .text_size(theme.text_body)
            .text_color(if self.selected {
                theme.text
            } else {
                theme.text_secondary
            })
            .when(self.selected, |item| item.font_weight(FontWeight::MEDIUM))
            .selected(self.selected)
            .child(highlight);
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
