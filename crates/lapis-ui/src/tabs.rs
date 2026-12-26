use std::{cell::RefCell, rc::Rc};

use gpui::{
    AnyElement, App, ElementId, FontWeight, IntoElement, KeyDownEvent, Pixels, RenderOnce,
    ScrollHandle, SharedString, Window, canvas, div, point, prelude::*, px, transparent_black,
};
use gpui_base::{LayoutDirection, Tab, spring};

use crate::focus::STEERED;
use crate::{ActiveTheme, ComponentMeta, ComponentUse, component_meta, motion};

static META: ComponentMeta = component_meta!("Tabs");

type ChangeHandler<T> = Rc<dyn Fn(T, &mut Window, &mut App) + 'static>;

/// Where the tabs were laid out in the last frame, relative to the row.
#[derive(Default)]
struct Measured {
    row_left: Pixels,
    /// Left edge and width of the contents of each tab.
    labels: Vec<(Pixels, Pixels)>,
}

/// A row of text tabs. The line under the selected tab slides to the next one.
/// Each tab stands for a value; the owner stores the selected value and passes
/// it back in.
#[derive(IntoElement)]
pub struct Tabs<T: Copy + PartialEq + 'static> {
    id: ElementId,
    items: Vec<Item<T>>,
    tight: bool,
    current: T,
    divider: bool,
    tools: Option<AnyElement>,
    on_change: Option<ChangeHandler<T>>,
    usage: ComponentUse,
}

struct Item<T> {
    value: T,
    label: SharedString,
    /// Number of items in it.
    count: Option<SharedString>,
    /// Whether the number is that of the unread items.
    is_unread: bool,
    /// Whether there is something new in it.
    is_fresh: bool,
}

impl<T: Copy + PartialEq + 'static> Tabs<T> {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, current: T) -> Self {
        Self {
            id: id.into(),
            items: Vec::new(),
            tight: false,
            current,
            divider: false,
            tools: None,
            on_change: None,
            usage: ComponentUse::new(&META),
        }
    }

    pub fn items(mut self, items: impl IntoIterator<Item = (T, impl Into<SharedString>)>) -> Self {
        let items = items.into_iter().map(|(value, label)| Item {
            value,
            label: label.into(),
            count: None,
            is_unread: false,
            is_fresh: false,
        });
        self.items = items.collect();
        self
    }

    fn change(mut self, tab: T, change: impl FnOnce(&mut Item<T>)) -> Self {
        if let Some(item) = self.items.iter_mut().find(|item| item.value == tab) {
            change(item);
        }
        self
    }

    /// Shows the number of items after the label of a tab. Call this after
    /// [`items`](Self::items).
    pub fn count(self, tab: T, count: impl Into<SharedString>) -> Self {
        self.change(tab, |item| item.count = Some(count.into()))
    }

    /// Shows the number of unread items after the label of a tab. Call this after
    /// [`items`](Self::items).
    pub fn unread(self, tab: T, count: impl Into<SharedString>) -> Self {
        self.change(tab, |item| {
            item.count = Some(count.into());
            item.is_unread = true;
        })
    }

    /// Marks a tab with a dot, for something new in it. Call this after
    /// [`items`](Self::items).
    pub fn fresh(self, tab: T) -> Self {
        self.change(tab, |item| item.is_fresh = true)
    }

    /// For many tabs in a narrow space: reduces the gaps, and lets the row
    /// scroll if that is not enough.
    pub fn tight(mut self, tight: bool) -> Self {
        self.tight = tight;
        self
    }

    /// Draws a hairline under the whole row.
    pub fn divider(mut self, divider: bool) -> Self {
        self.divider = divider;
        self
    }

    /// Placed at the other end of the row, for the contents of the selected tab.
    pub fn tools(mut self, tools: impl IntoElement) -> Self {
        self.tools = Some(tools.into_any_element());
        self
    }

    /// Called with the tab that was clicked or reached with the arrow keys.
    pub fn on_change(mut self, handler: impl Fn(T, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl<T: Copy + PartialEq + 'static> RenderOnce for Tabs<T> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let count = self.items.len();
        let values: Rc<[T]> = self.items.iter().map(|item| item.value).collect();
        let selected = values.iter().position(|value| *value == self.current);
        // `current` is only missing from the tabs by mistake.
        let selected = selected.unwrap_or(0);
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
            // Scrolls until the whole selected tab is visible.
            let room = shown.bounds().size.width;
            let at = -shown.offset().x;
            let left = left.max(px(0.));
            let to = at.min(left).max(left + width - room + px(4.)).max(px(0.));
            shown.set_offset(point(-to, px(0.)));
        }

        let theme = cx.theme();
        let (text, text_secondary, accent) = (theme.text, theme.text_secondary, theme.accent);
        let tabs = self.items.iter().enumerate().map(|(index, item)| {
            let (value, label) = (item.value, &item.label);
            let chosen = index == selected;
            let on_change = self.on_change.clone();
            let measured = measured.clone();
            let ink = if item.is_unread {
                accent
            } else {
                theme.text_tertiary
            };
            let amount = item.count.clone().map(|amount| {
                div()
                    .ml(px(if item.is_unread { 4. } else { 6. }))
                    .text_size(theme.text_caption)
                    .when(item.is_unread, |amount| {
                        amount.font_weight(FontWeight::SEMIBOLD)
                    })
                    .text_color(ink)
                    .child(amount)
            });
            let fresh = item.is_fresh.then(|| {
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
                        // gpui drops a refresh that is requested while drawing.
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
                        on_change(value, window, cx);
                    }
                })
                .child(
                    // The medium-weight copy keeps the width the label has when chosen,
                    // so choosing a tab does not shift its neighbors.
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
                    // At the top right corner of the label and its count.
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
            // Selection follows the arrow keys; the base list moves the focus.
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if let Some(on_change) = &on_key
                    && let Some(next) = step(event, selected, count, cx)
                {
                    on_change(values[next], window, cx);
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
                    .bottom_0()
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
            .relative()
            // Not a border, which would leave an odd height for the tabs.
            .when(self.divider, |control| {
                let line = div().absolute().left_0().right_0().bottom_0().h(px(1.));
                control.child(line.bg(theme.divider))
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
        let names = || {
            let names: Vec<_> = items.iter().map(|item| &*item.label).collect();
            names.join(" / ").into()
        };
        self.usage
            .props(|| format!("selected={selected}"))
            .text(names)
            .tag(control)
    }
}

/// The tab that an arrow, Home or End key selects, starting from `selected`.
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
