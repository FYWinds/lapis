use std::{cell::RefCell, rc::Rc};

use gpui::{
    AnyElement, App, ElementId, FontWeight, IntoElement, KeyDownEvent, Pixels, RenderOnce,
    ScrollHandle, SharedString, Window, canvas, div, point, prelude::*, px, transparent_black,
};
use gpui_base::{LayoutDirection, Tab, spring};

use crate::focus::STEERED;
use crate::{ActiveTheme, ComponentMeta, ComponentUse, component_meta, motion};

static META: ComponentMeta = component_meta!("Tabs");

type ChangeHandler = Rc<dyn Fn(usize, &mut Window, &mut App) + 'static>;

/// Where the tabs were laid out in the last frame, relative to the row.
#[derive(Default)]
struct Measured {
    row_left: Pixels,
    /// Left edge and width of what is in each tab.
    labels: Vec<(Pixels, Pixels)>,
}

/// A row of text tabs. A line under the chosen one slides to its new place.
/// The owner holds the index and passes it back in.
#[derive(IntoElement)]
pub struct Tabs {
    id: ElementId,
    items: Vec<SharedString>,
    /// Behind the labels: how much is in a tab.
    counts: Vec<(usize, SharedString)>,
    /// Which have something one has not seen.
    fresh: Vec<usize>,
    tight: bool,
    selected: usize,
    divider: bool,
    tools: Option<AnyElement>,
    on_change: Option<ChangeHandler>,
    usage: ComponentUse,
}

impl Tabs {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, selected: usize) -> Self {
        Self {
            id: id.into(),
            items: Vec::new(),
            counts: Vec::new(),
            fresh: Vec::new(),
            tight: false,
            selected,
            divider: false,
            tools: None,
            on_change: None,
            usage: ComponentUse::new(&META),
        }
    }

    pub fn items(mut self, items: impl IntoIterator<Item = impl Into<SharedString>>) -> Self {
        self.items = items.into_iter().map(Into::into).collect();
        self
    }

    /// Says behind the label of the tab at `index` how much is in it.
    pub fn count(mut self, index: usize, count: impl Into<SharedString>) -> Self {
        self.counts.push((index, count.into()));
        self
    }

    /// Marks the tab at `index` with a dot: there is something new in it.
    pub fn fresh(mut self, index: usize) -> Self {
        self.fresh.push(index);
        self
    }

    /// For many tabs in little room: they stand closer, and where that is not
    /// enough the row scrolls.
    pub fn tight(mut self, tight: bool) -> Self {
        self.tight = tight;
        self
    }

    /// Draws a hairline under the whole row.
    pub fn divider(mut self, divider: bool) -> Self {
        self.divider = divider;
        self
    }

    /// At the other end of the row, for what is in the chosen tab.
    pub fn tools(mut self, tools: impl IntoElement) -> Self {
        self.tools = Some(tools.into_any_element());
        self
    }

    /// Called with the index of the tab that was clicked or reached with the
    /// arrow keys.
    pub fn on_change(mut self, handler: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Tabs {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let count = self.items.len();
        let selected = self.selected;
        let measured = window
            .use_keyed_state((self.id.clone(), "measured"), cx, |_, _| {
                Rc::new(RefCell::new(Measured::default()))
            })
            .read(cx)
            .clone();
        let target = {
            let mut measured = measured.borrow_mut();
            measured.labels.resize(count, (px(0.), px(0.)));
            measured
                .labels
                .get(selected)
                .copied()
                .filter(|(_, width)| *width > px(0.))
        };
        // Until the labels have been laid out once there is nothing to slide to.
        let line = target.map(|(left, width)| {
            (
                spring(
                    (self.id.clone(), "left"),
                    left,
                    motion::snappy(),
                    window,
                    cx,
                ),
                spring(
                    (self.id.clone(), "width"),
                    width,
                    motion::snappy(),
                    window,
                    cx,
                ),
            )
        });

        let tight = self.tight;
        let scroll = window.use_keyed_state((self.id.clone(), "scroll"), cx, |_, _| {
            (ScrollHandle::new(), None::<usize>)
        });
        let shown = scroll.read(cx).0.clone();
        if tight
            && let Some((left, width)) = target
            && scroll.read(cx).1 != Some(selected)
            && shown.bounds().size.width > px(0.)
        {
            scroll.update(cx, |scroll, _| scroll.1 = Some(selected));
            // All of the chosen one is to be seen.
            let room = shown.bounds().size.width;
            let at = -shown.offset().x;
            let left = left.max(px(0.));
            let to = at.min(left).max(left + width - room + px(4.)).max(px(0.));
            shown.set_offset(point(-to, px(0.)));
        }

        let theme = cx.theme();
        let (text, text_secondary, accent) = (theme.text, theme.text_secondary, theme.accent);
        let tabs = self.items.iter().enumerate().map(|(index, label)| {
            let chosen = index == selected;
            let on_change = self.on_change.clone();
            let measured = measured.clone();
            let amount = self
                .counts
                .iter()
                .find(|(at, _)| *at == index)
                .map(|(_, amount)| {
                    div()
                        .ml(px(6.))
                        .text_size(theme.text_caption)
                        .text_color(theme.text_tertiary)
                        .child(amount.clone())
                });
            let fresh = self.fresh.contains(&index).then(|| {
                div()
                    .absolute()
                    .top(px(-1.))
                    .right(px(-8.))
                    .size(px(6.))
                    .rounded_full()
                    .bg(accent)
            });
            let place = canvas(
                move |bounds, window, _| {
                    let mut measured = measured.borrow_mut();
                    let placed = (bounds.left() - measured.row_left, bounds.size.width);
                    if let Some(slot) = measured.labels.get_mut(index)
                        && *slot != placed
                    {
                        *slot = placed;
                        // A redraw requested while drawing is dropped.
                        window.on_next_frame(|window, _| window.refresh());
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(2.))
            .right(px(2.));
            Tab::new(index)
                .selected(chosen)
                .set_position(index + 1, count)
                .flex_none()
                .relative()
                .h_full()
                .px(px(2.))
                .border_2()
                .border_color(transparent_black())
                .flex()
                .items_center()
                .rounded(theme.radius_sm)
                .cursor_pointer()
                .text_color(if chosen { text } else { text_secondary })
                // Set on every tab, chosen or not: hitboxes that come and go with
                // the selection would misplace the hover state for a frame.
                .hover(move |style| style.text_color(text))
                .focus_visible(move |style| style.border_color(accent))
                .on_click(move |_, window, cx| {
                    if !chosen && let Some(on_change) = &on_change {
                        on_change(index, window, cx);
                    }
                })
                .child(
                    // The medium-weight copy keeps the width the label has when chosen,
                    // so choosing a tab does not shift its neighbours.
                    div()
                        .relative()
                        .whitespace_nowrap()
                        .child(
                            div()
                                .invisible()
                                .font_weight(FontWeight::MEDIUM)
                                .child(label.clone()),
                        )
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .justify_center()
                                .when(chosen, |label| label.font_weight(FontWeight::MEDIUM))
                                .child(label.clone()),
                        ),
                )
                .children(amount)
                .children(fresh.map(|dot| {
                    // At the corner of the label with its count.
                    let line = theme.text_body * 1.5;
                    div().relative().h(line).child(dot)
                }))
                .child(place)
        });

        let on_key = self.on_change.clone();
        let row = gpui_base::Tabs::new(self.id.clone())
            .key_context(STEERED)
            .relative()
            .h_full()
            .flex()
            .items_center()
            .gap(px(if tight { 6. } else { 10. }))
            .mx(px(-4.))
            .text_size(theme.text_emphasis)
            // Selection follows the arrow keys; the base list moves focus along.
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if let Some(on_change) = &on_key
                    && let Some(next) = step(event, selected, count, cx)
                {
                    on_change(next, window, cx);
                }
            })
            .child(
                canvas(
                    {
                        let measured = measured.clone();
                        move |bounds, _, _| measured.borrow_mut().row_left = bounds.left()
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .children(tabs)
            .children(line.map(|(left, width)| {
                div()
                    .absolute()
                    .bottom(px(if self.divider && !tight { -1. } else { 0. }))
                    .left(left)
                    .w(width)
                    .h(px(2.))
                    .rounded_full()
                    .bg(theme.accent)
            }));

        let control = div()
            .h(px(44.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(16.))
            .when(self.divider, |control| {
                control.border_b_1().border_color(theme.divider)
            })
            .child(if tight {
                div()
                    .id("scroll")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .mx(px(-4.))
                    .px(px(4.))
                    .overflow_x_scroll()
                    .track_scroll(&shown)
                    .child(div().h_full().flex().child(row.flex_none()))
                    .into_any_element()
            } else {
                row.into_any_element()
            })
            .children(self.tools);

        let items = self.items;
        self.usage
            .props(|| format!("selected={selected}"))
            .text(|| items.join(" / ").into())
            .tag(control)
    }
}

/// The tab an arrow, Home or End key leads to from `selected`.
fn step(event: &KeyDownEvent, selected: usize, count: usize, cx: &App) -> Option<usize> {
    if count == 0 || event.keystroke.modifiers.modified() {
        return None;
    }
    let rtl = LayoutDirection::global(cx).is_rtl();
    let next = (selected + 1) % count;
    let previous = (selected + count - 1) % count;
    let target = match event.keystroke.key.as_str() {
        "left" if rtl => next,
        "left" => previous,
        "right" if rtl => previous,
        "right" => next,
        "home" => 0,
        "end" => count - 1,
        _ => return None,
    };
    (target != selected).then_some(target)
}
