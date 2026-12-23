use std::rc::Rc;

use gpui::{
    App, Bounds, ElementId, Entity, FocusHandle, FontWeight, IntoElement, Pixels, RenderOnce, Role,
    ScrollHandle, SharedString, Window, canvas, deferred, div, prelude::*, px,
};
use gpui_base::actions::{SelectDown, SelectUp};
use gpui_base::{Align, POPUP_PRIORITY, Placement, Positioner, Presence, Scrollbar};

use crate::focus::focus_ring;
use crate::{
    ActiveTheme, ComponentMeta, ComponentUse, Glass, Ground, Grounded, Icon, IconName,
    component_meta, motion,
};

static META: ComponentMeta = component_meta!("Select");

/// Rows shown before the list scrolls.
const VISIBLE_ROWS: f32 = 9.5;
const ROW_HEIGHT: Pixels = px(32.);
/// Space kept between the list and the window edge.
const WINDOW_MARGIN: Pixels = px(8.);

type ChangeHandler = Rc<dyn Fn(usize, &mut Window, &mut App) + 'static>;

/// One choice of a [`Select`].
#[derive(Clone)]
pub struct SelectOption {
    label: SharedString,
    detail: Option<SharedString>,
    disabled: bool,
}

impl SelectOption {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            detail: None,
            disabled: false,
        }
    }

    /// Secondary text after the label, such as a bitrate.
    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// Shown but cannot be chosen.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

/// State of a select, kept between frames.
struct SelectState {
    open: bool,
    highlighted: Option<usize>,
    trigger: Option<Bounds<Pixels>>,
    focus: FocusHandle,
    list_focus: FocusHandle,
    scroll: ScrollHandle,
}

/// A button that shows the selected option and opens the list of options below
/// it. The owner stores the selected index and passes it back in.
#[derive(IntoElement)]
pub struct Select {
    id: ElementId,
    options: Vec<SelectOption>,
    selected: usize,
    disabled: bool,
    quiet: bool,
    width: Option<Pixels>,
    on_change: Option<ChangeHandler>,
    usage: ComponentUse,
}

impl Select {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, selected: usize) -> Self {
        Self {
            id: id.into(),
            options: Vec::new(),
            selected,
            disabled: false,
            quiet: false,
            width: None,
            on_change: None,
            usage: ComponentUse::new(&META),
        }
    }

    pub fn options(mut self, options: impl IntoIterator<Item = SelectOption>) -> Self {
        self.options = options.into_iter().collect();
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Smaller and without a background, for the end of a row of tabs.
    pub fn quiet(mut self) -> Self {
        self.quiet = true;
        self
    }

    /// Sets a fixed width. By default, it is as wide as its longest label.
    pub fn width(mut self, width: Pixels) -> Self {
        self.width = Some(width);
        self
    }

    /// Called with the index of the option that was chosen.
    pub fn on_change(mut self, handler: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

/// The options that can be chosen, in order.
fn enabled(options: &[SelectOption]) -> impl DoubleEndedIterator<Item = usize> + '_ {
    options
        .iter()
        .enumerate()
        .filter(|(_, option)| !option.disabled)
        .map(|(index, _)| index)
}

fn open(
    state: &Entity<SelectState>,
    highlighted: Option<usize>,
    window: &mut Window,
    cx: &mut App,
) {
    let list_focus = state.update(cx, |state, cx| {
        state.open = true;
        state.highlighted = highlighted;
        if let Some(index) = highlighted {
            state.scroll.scroll_to_item(index);
        }
        cx.notify();
        state.list_focus.clone()
    });
    window.focus(&list_focus, cx);
}

fn close(state: &Entity<SelectState>, cx: &mut App) {
    state.update(cx, |state, cx| {
        state.open = false;
        cx.notify();
    });
}

/// Moves the highlight to the next option that can be chosen, `down` or up.
fn step(state: &Entity<SelectState>, options: &[SelectOption], down: bool, cx: &mut App) {
    state.update(cx, |state, cx| {
        let next = match (state.highlighted, down) {
            (None, true) => enabled(options).next(),
            (None, false) => enabled(options).next_back(),
            (Some(current), true) => enabled(options).find(|&index| index > current),
            (Some(current), false) => enabled(options).rev().find(|&index| index < current),
        };
        if let Some(next) = next {
            state.highlighted = Some(next);
            state.scroll.scroll_to_item(next);
            cx.notify();
        }
    });
}

impl RenderOnce for Select {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state((self.id.clone(), "state"), cx, |_, cx| SelectState {
            open: false,
            highlighted: None,
            trigger: None,
            focus: cx.focus_handle(),
            list_focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
        });
        let (is_open, highlighted, trigger_bounds, focus, list_focus, scroll) = {
            let state = state.read(cx);
            (
                state.open && !self.disabled,
                state.highlighted,
                state.trigger,
                state.focus.clone(),
                state.list_focus.clone(),
                state.scroll.clone(),
            )
        };
        let presence = Presence::new((self.id.clone(), "list"), is_open)
            .transition(motion::fade())
            .sample(window, cx);
        let quiet = self.quiet;
        let radius = if quiet { px(14.) } else { cx.theme().radius_md };
        let ring = focus_ring(&focus, radius, window, cx);
        let viewport = window.viewport_size();

        let options: Rc<[SelectOption]> = self.options.into();
        let selected = self.selected;
        let disabled = self.disabled;
        let on_change = self.on_change;
        // Opening highlights the chosen option, or the first one that can be chosen.
        let initial = options
            .get(selected)
            .filter(|option| !option.disabled)
            .map(|_| selected)
            .or_else(|| enabled(&options).next());
        let commit: ChangeHandler = Rc::new({
            let state = state.clone();
            let focus = focus.clone();
            move |index, window, cx| {
                close(&state, cx);
                window.focus(&focus, cx);
                if index != selected
                    && let Some(on_change) = &on_change
                {
                    on_change(index, window, cx);
                }
            }
        });

        let theme = cx.theme();
        let current = options.get(selected).map(|option| option.label.clone());
        let trigger = div()
            .id("trigger")
            .relative()
            .flex()
            .items_center()
            .rounded(radius)
            .map(|trigger| {
                if quiet {
                    trigger
                        .gap(px(4.))
                        .h(px(28.))
                        .pl(px(10.))
                        .pr(px(6.))
                        .text_size(theme.text_small)
                        .text_color(if is_open {
                            theme.text
                        } else {
                            theme.text_secondary
                        })
                        .when(is_open, |trigger| trigger.bg(theme.hover))
                } else {
                    trigger
                        .gap(px(8.))
                        .h(px(32.))
                        .when_some(self.width, |trigger, width| trigger.w(width))
                        .pl(px(12.))
                        .pr(px(8.))
                        .text_size(theme.text_body)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text)
                        .bg(theme.ink(if is_open { 0.12 } else { 0.07 }))
                }
            })
            .children(ring)
            .when(disabled, |trigger| trigger.opacity(0.4))
            .when(!disabled, |trigger| {
                let (pressed, active) = if quiet {
                    (theme.hover, theme.pressed)
                } else {
                    (theme.ink(0.12), theme.border_strong)
                };
                let text = theme.text;
                let state = state.clone();
                trigger
                    .cursor_pointer()
                    .hover(move |style| style.bg(pressed).text_color(text))
                    .active(move |style| style.bg(active))
                    .on_click(move |_, window, cx| {
                        if state.read(cx).open {
                            close(&state, cx);
                        } else {
                            open(&state, initial, window, cx);
                        }
                    })
            })
            .child(
                // As wide as the longest label, so choosing does not resize it.
                // Without a background, that would only look like a gap.
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .whitespace_nowrap()
                    .child(div().truncate().children(current.clone()))
                    .when(!quiet, |label| {
                        label.child(
                            div()
                                .h(px(0.))
                                .overflow_hidden()
                                .invisible()
                                .children(options.iter().map(|option| option.label.clone())),
                        )
                    }),
            )
            .child(
                Icon::new(if quiet {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronsUpDown
                })
                .size(px(13.))
                .color(theme.text_secondary),
            )
            .child(
                canvas(
                    {
                        let state = state.clone();
                        move |bounds, _, cx| {
                            state.update(cx, |state, _| state.trigger = Some(bounds));
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            );

        let list = trigger_bounds
            .filter(|_| presence.should_render())
            .map(|trigger_bounds| {
                let max_height =
                    (viewport.height - WINDOW_MARGIN * 2.).min(ROW_HEIGHT * VISIBLE_ROWS + px(10.));
                let rows = options.iter().enumerate().map(|(index, option)| {
                    let chosen = index == selected;
                    let lit = is_open && highlighted == Some(index) && !option.disabled;
                    div()
                        .id(index)
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .h(ROW_HEIGHT)
                        .pl(px(10.))
                        .pr(px(8.))
                        .ground(
                            Ground::new(theme.radius_sm)
                                .all_round()
                                .rest(lit.then_some(theme.hover)),
                        )
                        .role(Role::ListBoxOption)
                        .aria_selected(chosen)
                        .aria_disabled(option.disabled)
                        .when(lit, |row| row.aria_active_descendant())
                        .when(option.disabled, |row| row.text_color(theme.text_tertiary))
                        .when(!option.disabled && is_open, |row| {
                            let state = state.clone();
                            let commit = commit.clone();
                            row.cursor_pointer()
                                .on_mouse_move(move |_, _, cx| {
                                    if state.read(cx).highlighted != Some(index) {
                                        state.update(cx, |state, cx| {
                                            state.highlighted = Some(index);
                                            cx.notify();
                                        });
                                    }
                                })
                                .on_click(move |_, window, cx| commit(index, window, cx))
                        })
                        .child(
                            div()
                                .flex_1()
                                .whitespace_nowrap()
                                .when(chosen, |label| label.font_weight(FontWeight::MEDIUM))
                                .child(option.label.clone()),
                        )
                        .children(option.detail.clone().map(|detail| {
                            div()
                                .flex_none()
                                .whitespace_nowrap()
                                .text_size(theme.text_small)
                                .text_color(theme.text_on_glass)
                                .child(detail)
                        }))
                        .child(div().flex_none().size(px(14.)).when(chosen, |mark| {
                            mark.child(Icon::new(IconName::Check).size(px(14.)).color(theme.accent))
                        }))
                });

                let panel = div()
                    .id("list")
                    .track_focus(&list_focus)
                    .min_w(trigger_bounds.size.width)
                    .max_h(max_height)
                    .flex()
                    .flex_col()
                    .p(px(4.))
                    .relative()
                    .font(theme.font())
                    .text_size(theme.text_body)
                    .text_color(theme.text)
                    .opacity(presence.progress)
                    .role(Role::ListBox)
                    .child(Glass::small(theme.radius_lg).pane(cx))
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_col()
                            .min_h_0()
                            .child(
                                div()
                                    .id("rows")
                                    .flex()
                                    .flex_col()
                                    .overflow_y_scroll()
                                    .track_scroll(&scroll)
                                    .children(rows),
                            )
                            .child(Scrollbar::vertical(&scroll)),
                    )
                    .when(is_open, |panel| {
                        let (down, up, outside) = (state.clone(), state.clone(), state.clone());
                        let (down_options, up_options) = (options.clone(), options.clone());
                        panel
                            .on_action(move |_: &SelectDown, _, cx| {
                                step(&down, &down_options, true, cx)
                            })
                            .on_action(move |_: &SelectUp, _, cx| step(&up, &up_options, false, cx))
                            .on_mouse_down_out(move |event, _, cx| {
                                // A press on the trigger closes the list through its click.
                                if !trigger_bounds.contains(&event.position) {
                                    close(&outside, cx);
                                }
                            })
                    });

                let positioner = Positioner::side(trigger_bounds)
                    .placement(Placement::Bottom)
                    .align(Align::Start)
                    .offset(px(4.))
                    .margin(WINDOW_MARGIN);
                deferred(
                    if is_open {
                        positioner.occlude()
                    } else {
                        positioner
                    }
                    .child(panel),
                )
                .with_priority(POPUP_PRIORITY)
            });

        let mut root = gpui_base::Select::new(self.id)
            .open(is_open)
            .disabled(disabled)
            .focus_handle(&focus)
            .flex_none()
            .on_open_change({
                let state = state.clone();
                move |next, window, cx| {
                    if next {
                        open(&state, initial, window, cx);
                    } else {
                        close(&state, cx);
                    }
                }
            })
            .on_confirm(move |window, cx| {
                if let Some(index) = state.read(cx).highlighted {
                    commit(index, window, cx);
                }
            })
            .child(trigger)
            .children(list);
        if let Some(current) = current.clone() {
            root = root.accessibility_value(current);
        }

        let count = options.len();
        self.usage
            .props(|| format!("selected={selected} options={count} disabled={disabled}"))
            .text(|| current.unwrap_or_default())
            .tag(root)
    }
}
