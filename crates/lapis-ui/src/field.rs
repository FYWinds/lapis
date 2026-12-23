//! Controls that hold a value: text fields and the slider. Each renders a state
//! entity its owner creates and keeps.

use gpui::{
    AnyElement, App, ElementId, Entity, FocusHandle, Focusable, IntoElement, KeyDownEvent,
    MouseButton, RenderOnce, SharedString, Window, div, prelude::*, px, relative,
    transparent_black,
};
use gpui_base::input::{InputState, TextareaState};
use gpui_base::slider::SliderState;
use gpui_base::{Input, InputBase, SliderIndicator, SliderThumb, SliderTrack, Textarea};

use crate::focus::{STEERED, focus_of, focus_ring};
use crate::{
    ActiveTheme, ComponentMeta, ComponentUse, Glass, Icon, IconButton, IconName, clipboard,
    component_meta,
    metrics::{CAPSULE, centering},
};

static SEARCH: ComponentMeta = component_meta!("SearchField");
static TEXT: ComponentMeta = component_meta!("TextField");
static AREA: ComponentMeta = component_meta!("TextArea");
static SLIDER: ComponentMeta = component_meta!("Slider");

/// A single-line text field with a search icon. Create the state with
/// `InputState::new(window, cx).placeholder(..)`.
#[derive(IntoElement)]
pub struct SearchField {
    id: ElementId,
    state: Entity<InputState>,
    hint: Option<SharedString>,
    glass: bool,
    usage: ComponentUse,
}

impl SearchField {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, state: &Entity<InputState>) -> Self {
        Self {
            id: id.into(),
            state: state.clone(),
            hint: None,
            glass: false,
            usage: ComponentUse::new(&SEARCH),
        }
    }

    /// A short note at the trailing edge, such as the shortcut that focuses the field.
    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = Some(hint.into());
        self
    }
}

impl SearchField {
    /// A capsule of the top bar rather than a field in a page.
    pub fn glass(mut self) -> Self {
        self.glass = true;
        self
    }
}

impl RenderOnce for SearchField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focused = self.state.read(cx).focus_handle(cx).is_focused(window);
        let theme = cx.theme();
        let accent = theme.accent;
        let state = self.state.clone();

        let field = InputBase::new(self.id)
            .flex()
            .items_center()
            .gap(px(8.))
            .relative()
            .h(px(if self.glass { CAPSULE } else { 32. }))
            .px(px(12.))
            .rounded_full()
            .cursor_text()
            .when(!self.glass, |field| field.bg(theme.hover))
            .when(!focused, |field| {
                let hover = if self.glass {
                    theme.hover
                } else {
                    theme.pressed
                };
                field.hover(move |style| style.bg(hover))
            })
            .border_1()
            .border_color(transparent_black())
            .text_size(theme.text_body)
            .focused(focused)
            .styles(move |styles| styles.focused(move |style| style.border_color(accent)))
            .on_key_down(leave)
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                state.update(cx, |state, cx| state.focus(window, cx));
                // Keeps a focusable ancestor from taking the focus back.
                window.prevent_default();
            })
            .when(self.glass, |field| {
                field.child(Glass::small(px(CAPSULE / 2.)).pane(cx))
            })
            .child(
                Icon::new(IconName::Search)
                    .size(px(15.))
                    .color(theme.text_tertiary),
            )
            .child(
                clipboard::serve(div().flex_1().min_w_0(), &self.state, cx)
                    .child(Input::new(&self.state)),
            )
            .children(self.hint.map(|hint| {
                div()
                    .flex_none()
                    .px(px(5.))
                    .rounded(theme.radius_xs)
                    .border_1()
                    .border_color(theme.border)
                    .text_size(theme.text_caption)
                    .text_color(theme.text_tertiary)
                    .child(hint)
            }));
        self.usage.props(|| format!("focused={focused}")).tag(field)
    }
}

/// The first Esc only leaves the field. A dialog around it takes the key before
/// this does.
fn leave(event: &KeyDownEvent, window: &mut Window, cx: &mut App) {
    if event.keystroke.key == "escape" {
        cx.stop_propagation();
        window.blur(cx);
    }
}

/// The box around text that is typed, how much of it there is, and what is
/// wrong with it.
struct Frame {
    focus: FocusHandle,
    /// How many characters there are, and how many there may be.
    count: Option<(usize, usize)>,
    error: Option<SharedString>,
    area: bool,
    icon: Option<IconName>,
    clear: Option<AnyElement>,
}

impl Frame {
    fn render(
        self,
        id: ElementId,
        input: AnyElement,
        window: &Window,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let focused = self.focus.is_focused(window);
        let border = if self.error.is_some() {
            theme.danger
        } else if focused {
            theme.accent
        } else {
            transparent_black()
        };
        let (rest, hover) = if focused { (0.05, 0.05) } else { (0.07, 0.1) };
        let hover = theme.ink(hover);
        let focus = self.focus;
        let count = self.count.map(|(count, most)| {
            div()
                .flex_none()
                .text_size(theme.text_caption)
                .text_color(theme.text_tertiary)
                .child(format!("{count}/{most}"))
        });
        let area = self.area;
        let field = div()
            .id(id)
            .relative()
            .flex()
            .gap(px(7.))
            .px(px(10.))
            .rounded(theme.radius_md)
            .border_1()
            .border_color(border)
            .bg(theme.ink(rest))
            .hover(move |style| style.bg(hover))
            .cursor_text()
            .text_size(theme.text_body)
            .on_key_down(leave)
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                focus.focus(window, cx);
                // Keeps a focusable ancestor from taking the focus back.
                window.prevent_default();
            })
            .children(
                self.icon
                    .map(|icon| Icon::new(icon).size(px(15.)).color(theme.text_tertiary)),
            )
            .child(div().flex_1().min_w_0().child(input))
            .children(self.clear.map(|clear| div().mr(px(-4.)).child(clear)))
            .map(|field| {
                if area {
                    let count = count.map(|count| count.absolute().right(px(10.)).bottom(px(5.)));
                    field.pt(px(8.)).pb(px(22.)).children(count)
                } else {
                    field.h(px(32.)).items_center().children(count)
                }
            });
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(field)
            .children(self.error.map(|error| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .text_size(theme.text_small)
                    .text_color(theme.danger)
                    .child(Icon::new(IconName::CircleAlert).size(px(13.)))
                    .child(error)
            }))
    }
}

/// A field for one line of text, as wide as what it is in. Create the state
/// with `InputState::new(window, cx).placeholder(..)`.
#[derive(IntoElement)]
pub struct TextField {
    id: ElementId,
    state: Entity<InputState>,
    max: Option<usize>,
    icon: Option<IconName>,
    clears: bool,
    error: Option<SharedString>,
    usage: ComponentUse,
}

impl TextField {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, state: &Entity<InputState>) -> Self {
        Self {
            id: id.into(),
            state: state.clone(),
            max: None,
            icon: None,
            clears: false,
            error: None,
            usage: ComponentUse::new(&TEXT),
        }
    }

    /// What kind of thing is typed.
    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    /// A button empties it, once there is something.
    pub fn clears(mut self) -> Self {
        self.clears = true;
        self
    }

    /// Takes no more characters than this, and says how many there are.
    pub fn max(mut self, max: usize) -> Self {
        self.max = Some(max);
        self
    }

    /// What is wrong with the text, under it.
    pub fn error(mut self, error: Option<impl Into<SharedString>>) -> Self {
        self.error = error.map(Into::into);
        self
    }
}

impl RenderOnce for TextField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        if let Some(max) = self.max {
            let limited = window.use_keyed_state((self.id.clone(), "max"), cx, |_, _| 0);
            if *limited.read(cx) != max {
                limited.update(cx, |limited, _| *limited = max);
                self.state.update(cx, |state, cx| {
                    state.set_validator(move |text, _| text.chars().count() <= max, cx);
                });
            }
        }
        let state = self.state.read(cx);
        let cleared = self.state.clone();
        let clear = (self.clears && !state.value().is_empty()).then(|| {
            IconButton::new("clear", IconName::X)
                .size(px(20.))
                .icon_size(px(12.))
                .on_click(move |_, window, cx| {
                    cleared.update(cx, |state, cx| {
                        state.set_value("", window, cx);
                        state.focus_handle(cx).focus(window, cx);
                    });
                })
                .into_any_element()
        });
        let frame = Frame {
            focus: state.focus_handle(cx),
            count: self.max.map(|max| (state.value().chars().count(), max)),
            error: self.error,
            area: false,
            icon: self.icon,
            clear,
        };
        let field = frame.render(
            self.id,
            clipboard::serve(div().w_full(), &self.state, cx)
                .child(Input::new(&self.state))
                .into_any_element(),
            window,
            cx,
        );
        self.usage.tag(field)
    }
}

/// A field for several lines of text. Create the state with
/// `TextareaState::new(window, cx).placeholder(..)`.
#[derive(IntoElement)]
pub struct TextArea {
    id: ElementId,
    state: Entity<TextareaState>,
    rows: usize,
    max: Option<usize>,
    error: Option<SharedString>,
    usage: ComponentUse,
}

impl TextArea {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, state: &Entity<TextareaState>) -> Self {
        Self {
            id: id.into(),
            state: state.clone(),
            rows: 4,
            max: None,
            error: None,
            usage: ComponentUse::new(&AREA),
        }
    }

    /// How many lines it shows; 4 unless set. More of them scroll.
    pub fn rows(mut self, rows: usize) -> Self {
        self.rows = rows;
        self
    }

    /// Says how many characters there are of this many. More can be typed, so
    /// that a long text can be shortened: mark that as an [error](Self::error).
    pub fn max(mut self, max: usize) -> Self {
        self.max = Some(max);
        self
    }

    /// What is wrong with the text, under it.
    pub fn error(mut self, error: Option<impl Into<SharedString>>) -> Self {
        self.error = error.map(Into::into);
        self
    }
}

impl RenderOnce for TextArea {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = self.state.read(cx);
        let frame = Frame {
            focus: state.focus_handle(cx),
            count: self.max.map(|max| (state.value().chars().count(), max)),
            error: self.error,
            area: true,
            icon: None,
            clear: None,
        };
        // The lines of 13 with a height of 1.55.
        let input = clipboard::serve(div(), &self.state, cx)
            .h(px(20.) * self.rows as f32)
            .line_height(px(20.))
            .child(Textarea::new(&self.state))
            .into_any_element();
        let field = frame.render(self.id, input, window, cx);
        self.usage.tag(field)
    }
}

/// A horizontal slider. Create the state with
/// `SliderState::new().min(..).max(..).default_value(..)` and observe it to
/// re-render while it is dragged.
#[derive(IntoElement)]
pub struct Slider {
    state: Entity<SliderState>,
    large: bool,
    marks: Vec<f32>,
    usage: ComponentUse,
}

impl Slider {
    #[track_caller]
    pub fn new(state: &Entity<SliderState>) -> Self {
        Self {
            state: state.clone(),
            large: false,
            marks: Vec::new(),
            usage: ComponentUse::new(&SLIDER),
        }
    }

    /// For one that is a setting: the thumb is larger, and has a halo under the
    /// pointer.
    pub fn large(mut self) -> Self {
        self.large = true;
        self
    }

    /// Small lines at these values.
    pub fn marks(mut self, marks: impl IntoIterator<Item = f32>) -> Self {
        self.marks = marks.into_iter().collect();
        self
    }
}

impl RenderOnce for Slider {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = self.state.read(cx);
        let fraction = state.percentage().end;
        let (min, max) = (state.min_value(), state.max_value());
        let id = ElementId::from(("slider-focus", self.state.entity_id()));
        let focus = focus_of(&id, window, cx).tab_stop(true);
        let ring = focus_ring(&focus, px(7.), window, cx);
        let theme = cx.theme();
        let (height, thumb) = if self.large { (24., 14.) } else { (16., 12.) };
        let rail = centering(px(height), px(4.), window);
        let halo = theme.accent_soft;
        // The value is where the pointer is, so the ends are those of the track.
        let marks = self.marks.iter().map(|mark| {
            div()
                .absolute()
                .top(centering(px(height), px(10.), window))
                .left(relative((mark - min) / (max - min)))
                .ml(-window.box_length(px(2.)) / 2.)
                .w(px(2.))
                .h(px(10.))
                .rounded(px(1.))
                .bg(theme.track)
        });
        let line = || div().absolute().top(rail).left_0().h(px(4.)).rounded_full();

        let slider = gpui_base::Slider::new(&self.state)
            .track_focus(&focus)
            .w_full()
            .h(px(height))
            .cursor_pointer()
            .child(
                SliderTrack::new(&self.state)
                    .group("slider")
                    .relative()
                    .size_full()
                    .children(marks)
                    .child(line().w_full().bg(theme.track))
                    .child(
                        SliderIndicator::new(&self.state)
                            .absolute()
                            .top(rail)
                            .left_0()
                            .w_full()
                            .h(px(4.))
                            .child(
                                line()
                                    .top_0()
                                    .right(relative(1. - fraction))
                                    .bg(theme.accent),
                            ),
                    )
                    .child(
                        SliderThumb::new(&self.state)
                            .absolute()
                            .top(centering(px(height), px(thumb), window))
                            .left(relative(fraction))
                            .ml(-window.box_length(px(thumb)) / 2.)
                            .size(px(thumb))
                            .rounded_full()
                            .when(self.large, |thumb| {
                                thumb.child(
                                    div()
                                        .absolute()
                                        .inset(px(-5.))
                                        .rounded_full()
                                        .group_hover("slider", move |style| style.bg(halo)),
                                )
                            })
                            .child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .rounded_full()
                                    .bg(theme.thumb)
                                    .shadow(theme.shadow_thumb()),
                            )
                            .children(ring),
                    ),
            );
        self.usage
            .props(|| format!("fraction={fraction:.2}"))
            // The arrows are for it while it has the focus.
            .tag(div().w_full().key_context(STEERED).child(slider))
    }
}
