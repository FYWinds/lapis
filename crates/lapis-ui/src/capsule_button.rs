use std::rc::Rc;

use gpui::{
    App, ClickEvent, ElementId, IntoElement, RenderOnce, SharedString, Window, prelude::*, px,
};

use crate::floating::{self, TipAnchor};
use crate::focus::{PRESSED, focus_of, focus_ring};
use crate::{ActiveTheme, ComponentMeta, ComponentUse, Icon, IconName, component_meta};

static META: ComponentMeta = component_meta!("CapsuleButton");

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// One of the things a floating bar of glass offers to do.
#[derive(IntoElement)]
pub struct CapsuleButton {
    id: ElementId,
    icon: IconName,
    label: SharedString,
    is_short: bool,
    is_danger: bool,
    disabled: bool,
    locked: Option<SharedString>,
    on_click: Option<ClickHandler>,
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
            disabled: false,
            locked: None,
            on_click: None,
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

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Why it does nothing now; see [`Button::locked`](crate::Button::locked).
    pub fn locked(mut self, why: Option<SharedString>) -> Self {
        self.locked = why;
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for CapsuleButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = focus_of(&self.id, window, cx);
        let ring = focus_ring(&focus, px(16.), window, cx);
        let theme = cx.theme();
        let pressed = theme.pressed;
        let ink = if self.is_danger {
            theme.danger
        } else {
            theme.text
        };
        let (faded, anchor) = (self.disabled || self.locked.is_some(), TipAnchor::new());
        let mut button = gpui_base::Button::new(self.id.clone())
            .relative()
            .track_focus(&focus)
            .key_context(PRESSED)
            .flex_none()
            .h(px(32.))
            .px(px(10.))
            .gap(px(6.))
            .rounded(px(16.))
            .text_size(theme.text_body)
            .text_color(ink)
            .whitespace_nowrap()
            .disabled(self.disabled)
            .when(faded, |button| button.opacity(0.4))
            .when(!faded, |button| {
                button
                    .cursor_pointer()
                    .hover(move |style| style.bg(pressed))
            })
            .child(Icon::new(self.icon).size(px(15.)).color(ink))
            .children((!self.is_short).then(|| self.label.clone()))
            .children(ring);
        let tip = self.is_short.then(|| self.label.clone());
        if let Some(tip) = self.locked.clone().or(tip).filter(|_| !self.disabled) {
            let (id, at) = (self.id.clone(), anchor.clone());
            button = button.on_hover(move |hovered, window, cx| {
                floating::hover_tip(&id, at.bounds(), &tip, *hovered, window, cx);
            });
        }
        if let Some(why) = self.locked {
            let (id, at) = (self.id.clone(), anchor.clone());
            button = button.on_click(move |_, window, cx| {
                floating::flash_tip(&id, at.bounds(), why.clone(), window, cx);
            });
        } else if let Some(on_click) = self.on_click {
            button = button.on_click(move |event, window, cx| on_click(event, window, cx));
        }
        let label = self.label;
        self.usage
            .text(|| label)
            .tag(floating::measured(button, anchor.cell()))
    }
}
