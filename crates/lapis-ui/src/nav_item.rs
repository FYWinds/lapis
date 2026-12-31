use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, Bounds, ClickEvent, Div, ElementId, FontWeight, IntoElement, Pixels, RenderOnce,
    ScrollHandle, SharedString, Window, canvas, div, prelude::*, px,
};

use crate::focus::{PRESSED, focus_of, focus_ring};
use crate::{
    ActiveTheme, BarButton, ComponentMeta, ComponentUse, Ground, Grounded, Icon, IconName, Wording,
    component_meta, metrics::centering,
};

static META: ComponentMeta = component_meta!("NavItem");

/// Space kept between an item scrolled into view and the edge, which fades.
const ROOM: Pixels = px(20.);

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;
type ToolHandler = Rc<dyn Fn(&mut Window, &mut App)>;

/// An entry of the sidebar that switches the page.
///
/// Stack items without a gap: their [grounds](Ground) already leave space.
#[derive(IntoElement)]
pub struct NavItem {
    id: ElementId,
    icon: IconName,
    label: Wording,
    selected: bool,
    held: bool,
    height: f32,
    /// Shows a grip, for items that can be moved.
    grip: bool,
    /// Being dragged by the user.
    lifted: bool,
    /// The dragged content can be dropped here, and whether it would be now.
    target: Option<bool>,
    /// Shows only the icon, where there is no room for the label.
    bare: bool,
    tool: Option<(IconName, SharedString, ToolHandler)>,
    within: Option<ScrollHandle>,
    on_click: Option<ClickHandler>,
    usage: ComponentUse,
}

impl NavItem {
    /// Height of an item, including the space around its ground.
    pub const HEIGHT: f32 = 38.;

    #[track_caller]
    pub fn new(id: impl Into<ElementId>, icon: IconName, label: impl Into<Wording>) -> Self {
        Self {
            id: id.into(),
            icon,
            label: label.into(),
            selected: false,
            held: false,
            height: Self::HEIGHT,
            grip: false,
            lifted: false,
            target: None,
            bare: false,
            tool: None,
            within: None,
            on_click: None,
            usage: ComponentUse::new(&META),
        }
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Looks pressed. For an item whose menu is open.
    pub fn held(mut self, held: bool) -> Self {
        self.held = held;
        self
    }

    pub fn grip(mut self, grip: bool) -> Self {
        self.grip = grip;
        self
    }

    pub fn lifted(mut self, lifted: bool) -> Self {
        self.lifted = lifted;
        self
    }

    /// Highlights the item while something is dragged that can be dropped on it,
    /// and more strongly if the pointer is over it.
    pub fn target(mut self, target: Option<bool>) -> Self {
        self.target = target;
        self
    }

    pub fn bare(mut self, bare: bool) -> Self {
        self.bare = bare;
        self
    }

    /// Adds a small button at the end.
    pub fn tool(
        mut self,
        icon: IconName,
        tooltip: impl Into<SharedString>,
        on_click: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.tool = Some((icon, tooltip.into(), Rc::new(on_click)));
        self
    }

    /// Scrolls `scroll` to bring the item into view when it gets keyboard focus.
    pub fn within(mut self, scroll: &ScrollHandle) -> Self {
        self.within = Some(scroll.clone());
        self
    }

    /// Uses a smaller height, for low windows.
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

/// Returns the focus ring, and scrolls the item into view when it appears.
fn seen(
    ring: Option<Div>,
    id: &ElementId,
    within: ScrollHandle,
    window: &mut Window,
    cx: &mut App,
) -> Option<Div> {
    let shown = window
        .use_keyed_state((id.clone(), "ring"), cx, |_, _| Rc::new(Cell::new(false)))
        .read(cx)
        .clone();
    let appears = !shown.replace(ring.is_some());
    let ring = ring?;
    if !appears {
        return Some(ring);
    }
    let measure = canvas(
        move |bounds: Bounds<Pixels>, window, _| {
            let (view, mut offset) = (within.bounds(), within.offset());
            let above = view.top() + ROOM - bounds.top();
            let below = bounds.bottom() + ROOM - view.bottom();
            if above > px(0.) {
                offset.y = (offset.y + above).min(px(0.));
            } else if below > px(0.) {
                offset.y -= below;
            } else {
                return;
            }
            within.set_offset(offset);
            // gpui drops a refresh that is requested while drawing.
            window.on_next_frame(|window, _| window.refresh());
        },
        |_, _, _, _| {},
    );
    Some(ring.child(measure.absolute().inset_0()))
}

impl RenderOnce for NavItem {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = focus_of(&self.id, window, cx);
        let ring = focus_ring(&focus, cx.theme().radius_md, window, cx);
        let ring = match self.within {
            Some(within) => seen(ring, &self.id, within, window, cx),
            None => ring,
        };
        let theme = cx.theme();
        // A selected item keeps its tint under the pointer.
        let (rest, hover, pressed) = if self.target == Some(true) {
            let color = theme.accent.opacity(0.3);
            (Some(color), color, color)
        } else if self.selected {
            (
                Some(theme.accent_soft),
                theme.accent_soft,
                theme.accent.opacity(0.22),
            )
        } else {
            (
                match self.target {
                    Some(_) => Some(theme.hover),
                    None => self.held.then_some(theme.pressed),
                },
                theme.hover,
                theme.pressed,
            )
        };

        // Unlike the item of the current page, which has a similar tint.
        let ring = if self.target == Some(true) {
            Some(div().absolute().border_1().border_color(theme.accent))
        } else {
            ring
        };
        let ground = Ground::new(theme.radius_md).ring(ring);
        let ground = if self.lifted {
            // The item stays pressed until it is dropped.
            let color = theme.ink(0.14);
            let shadow = theme.shadow_raised();
            ground.rest(color).pressed(color).shadow(shadow)
        } else {
            ground.rest(rest).hover(hover).pressed(pressed)
        };
        let grip = self.grip.then(|| {
            div().flex_none().ml(px(-6.)).mr(px(-4.)).child(
                Icon::new(IconName::Grip)
                    .size(px(14.))
                    .color(theme.text_tertiary),
            )
        });
        let label = (!self.bare).then(|| {
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(self.label.clone())
        });

        let is_lit = self.selected || self.target.is_some();
        let id = ElementId::from((self.id.clone(), "item"));
        let mut item = gpui_base::Button::new(self.id)
            .track_focus(&focus)
            .key_context(PRESSED)
            .w_full()
            .h(px(self.height))
            .px(px(10.))
            .when(self.tool.is_some(), |item| item.pr(px(34.)))
            .gap(px(10.))
            .when(!self.bare, |item| item.justify_start())
            .when(self.grip, |item| item.cursor_grab())
            .text_size(theme.text_body)
            .text_color(if is_lit {
                theme.text
            } else {
                theme.text_secondary
            })
            .when(self.selected, |item| item.font_weight(FontWeight::MEDIUM))
            .selected(self.selected)
            .ground(ground)
            .children(grip)
            .child(Icon::new(self.icon).size(px(17.)).color(
                if self.selected || self.target == Some(true) {
                    theme.accent
                } else {
                    theme.text_secondary
                },
            ))
            .children(label);
        if let Some(on_click) = self.on_click {
            item = item.on_click(on_click);
        }

        let tool = self.tool.map(|(icon, tooltip, on_click)| {
            div()
                .absolute()
                .right(px(4.))
                .top(centering(px(self.height), px(26.), window))
                // Keeps presses off the item, where they could start a drag.
                .occlude()
                .child(
                    BarButton::new("tool", icon)
                        .size(px(26.))
                        .icon_size(px(15.))
                        .tooltip(tooltip)
                        .act(move |window, cx| {
                            on_click(window, cx);
                            None
                        }),
                )
        });
        let item = div().id(id).relative().w_full().child(item).children(tool);
        let (selected, label) = (self.selected, self.label);
        self.usage
            .props(|| format!("selected={selected}"))
            .text(|| label.text().clone())
            .tag(item)
    }
}
