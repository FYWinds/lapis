use std::{cell::RefCell, rc::Rc};

use gpui::{
    App, ElementId, FontWeight, IntoElement, KeyDownEvent, Pixels, RenderOnce, SharedString,
    Window, canvas, div, prelude::*, px,
};
use gpui_base::{LayoutDirection, Tab, spring};

use crate::{ActiveTheme, ComponentMeta, ComponentUse, component_meta, motion};

static META: ComponentMeta = component_meta!("Tabs");

type ChangeHandler = Rc<dyn Fn(usize, &mut Window, &mut App) + 'static>;

/// Where the labels were laid out in the last frame, relative to the row.
#[derive(Default)]
struct Measured {
    row_left: Pixels,
    /// Left edge and width of each label.
    labels: Vec<(Pixels, Pixels)>,
}

/// A row of text tabs. A line under the chosen one slides to its new place.
/// The owner holds the index and passes it back in.
#[derive(IntoElement)]
pub struct Tabs {
    id: ElementId,
    items: Vec<SharedString>,
    /// Behind the label of a tab: how much is in it.
    count: Option<(usize, SharedString)>,
    selected: usize,
    divider: bool,
    on_change: Option<ChangeHandler>,
    usage: ComponentUse,
}

impl Tabs {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, selected: usize) -> Self {
        Self {
            id: id.into(),
            items: Vec::new(),
            count: None,
            selected,
            divider: false,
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
        self.count = Some((index, count.into()));
        self
    }

    /// Draws a hairline under the whole row.
    pub fn divider(mut self, divider: bool) -> Self {
        self.divider = divider;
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

        let theme = cx.theme();
        let (text, text_secondary, hover) = (theme.text, theme.text_secondary, theme.hover);
        let tabs = self.items.iter().enumerate().map(|(index, label)| {
            let chosen = index == selected;
            let on_change = self.on_change.clone();
            let measured = measured.clone();
            let amount = self
                .count
                .as_ref()
                .filter(|(at, _)| *at == index)
                .map(|(_, amount)| {
                    div()
                        .ml(px(6.))
                        .text_size(theme.text_small)
                        .text_color(theme.text_tertiary)
                        .child(amount.clone())
                });
            Tab::new(index)
                .selected(chosen)
                .set_position(index + 1, count)
                .flex_none()
                .h(px(38.))
                .px(px(4.))
                .flex()
                .items_center()
                .rounded(theme.radius_sm)
                .cursor_pointer()
                .text_color(if chosen { text } else { text_secondary })
                // Set on every tab, chosen or not: hitboxes that come and go with
                // the selection would misplace the hover state for a frame.
                .hover(move |style| style.text_color(text))
                .focus_visible(move |style| style.bg(hover))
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
                        )
                        .child(
                            canvas(
                                move |bounds, window, _| {
                                    let mut measured = measured.borrow_mut();
                                    let placed =
                                        (bounds.left() - measured.row_left, bounds.size.width);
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
                            .left_0()
                            .size_full(),
                        ),
                )
                .children(amount)
        });

        let on_key = self.on_change.clone();
        let row = gpui_base::Tabs::new(self.id.clone())
            .relative()
            .flex()
            .items_center()
            .gap(px(14.))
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
                    .bottom(px(if self.divider { -1. } else { 0. }))
                    .left(left)
                    .w(width)
                    .h(px(2.))
                    .rounded_full()
                    .bg(theme.accent)
            }));

        let control = div()
            .flex()
            .when(self.divider, |control| {
                control.border_b_1().border_color(theme.divider)
            })
            .child(row);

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
