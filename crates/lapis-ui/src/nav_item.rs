use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, Bounds, ClickEvent, Div, ElementId, FontWeight, IntoElement, Pixels, RenderOnce,
    ScrollHandle, SharedString, StyleRefinement, Window, canvas, div, prelude::*, px,
};

use crate::focus::{PRESSED, focus_of, focus_ring};
use crate::{
    ActiveTheme, BarButton, ComponentMeta, ComponentUse, Icon, IconName, Wording, component_meta,
    metrics::centering,
};

static META: ComponentMeta = component_meta!("NavItem");

/// Items do not nest, so one name serves every item.
const GROUP: &str = "nav-item";

/// What is left between an item that was scrolled to and the edge, which fades.
const ROOM: Pixels = px(20.);

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;
type ToolHandler = Rc<dyn Fn(&mut Window, &mut App)>;

/// An entry of the sidebar that switches the page.
///
/// Stack items without a gap: each one is a pixel taller on both sides than
/// its highlight, so the pointer is never between two items while the
/// highlights still stand apart.
#[derive(IntoElement)]
pub struct NavItem {
    id: ElementId,
    icon: IconName,
    label: Wording,
    selected: bool,
    held: bool,
    height: f32,
    /// Shown as something that can be moved.
    grip: bool,
    /// In the user's hand.
    lifted: bool,
    /// Only its icon, where there is no room for more.
    bare: bool,
    tool: Option<(IconName, SharedString, ToolHandler)>,
    within: Option<ScrollHandle>,
    on_click: Option<ClickHandler>,
    usage: ComponentUse,
}

impl NavItem {
    /// Height of an item, the pixel above and below its highlight included.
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

    /// Looks pressed, while its menu is open.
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

    /// Scrolls this until the item is in view when the keys come to it.
    pub fn within(mut self, scroll: &ScrollHandle) -> Self {
        self.within = Some(scroll.clone());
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

/// The focus ring, which when it appears brings itself into view.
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
            // A redraw asked for while drawing is dropped.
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
            .when(self.bare, |highlight| highlight.justify_center())
            .map(|highlight| {
                if self.lifted {
                    let (shadow, bg) = (theme.shadow_raised(), theme.ink(0.14));
                    // Only an element with such a style learns that it is
                    // let go, and it has that style when it is put down.
                    let pressed = move |style: StyleRefinement| style.bg(bg);
                    return highlight.bg(bg).shadow(shadow).group_active(GROUP, pressed);
                }
                highlight
                    .when_some(rest, |highlight, color| highlight.bg(color))
                    .group_hover(GROUP, move |style| style.bg(hover))
                    .group_active(GROUP, move |style| style.bg(pressed))
            })
            .when(self.grip, |highlight| {
                highlight.cursor_grab().child(
                    div().flex_none().ml(px(-6.)).mr(px(-4.)).child(
                        Icon::new(IconName::Grip)
                            .size(px(14.))
                            .color(theme.text_tertiary),
                    ),
                )
            })
            .when(self.tool.is_some(), |highlight| highlight.pr(px(34.)))
            .child(Icon::new(self.icon).size(px(17.)).color(if self.selected {
                theme.accent
            } else {
                theme.text_secondary
            }))
            .when(!self.bare, |highlight| {
                highlight.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(self.label.clone()),
                )
            })
            // On its edge: there is no room around an item where it would show.
            .children(ring.map(|ring| ring.inset_0().rounded(theme.radius_md)));

        let id = ElementId::from((self.id.clone(), "item"));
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

        let tool = self.tool.map(|(icon, tooltip, on_click)| {
            div()
                .absolute()
                .right(px(4.))
                .top(centering(px(self.height), px(26.), window))
                // It is not a press on the item, which could be the start of
                // moving it.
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
