use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, ElementId, Entity, FocusHandle, Focusable as _, FontWeight,
    IntoElement, MouseButton, ParentElement, Pixels, RenderOnce, ScrollHandle, SharedString,
    Window, div, prelude::*, px, relative, with_effect,
};
use gpui_base::Scrollbar;
use gpui_base::input::InputState;

use crate::focus::focus_of;
use crate::modal::{Handler, Shown, child_id, hold_focus, parting, shown};
use crate::text::parts as text;
use crate::{
    ActiveTheme, Button, ButtonVariant, ComponentMeta, ComponentUse, Glass, IconButton, IconName,
    component_meta, motion, window_controls,
};

static DIALOG: ComponentMeta = component_meta!("Dialog");
static CONFIRM_DIALOG: ComponentMeta = component_meta!("ConfirmDialog");

/// What a dialog leaves of the window at least, on both sides together.
const AROUND: (f32, f32) = (48., 96.);

/// A modal panel centred in the window over a scrim. The owner holds whether
/// it is open and closes it from `on_close`.
///
/// Its main button is the last one that is [`Primary`](ButtonVariant::Primary)
/// or [`Danger`](ButtonVariant::Danger): focus starts there unless there is
/// something to fill in, and Enter in a text field is a click on it.
#[derive(IntoElement)]
pub struct Dialog {
    id: ElementId,
    open: bool,
    title: SharedString,
    description: Option<SharedString>,
    width: Pixels,
    body: Vec<AnyElement>,
    buttons: Vec<Button>,
    dismissible: bool,
    first: Option<FocusHandle>,
    on_close: Option<Handler>,
    usage: ComponentUse,
}

impl Dialog {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, open: bool) -> Self {
        Self {
            id: id.into(),
            open,
            title: SharedString::default(),
            description: None,
            width: px(420.),
            body: Vec::new(),
            buttons: Vec::new(),
            dismissible: true,
            first: None,
            on_close: None,
            usage: ComponentUse::new(&DIALOG),
        }
    }

    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = title.into();
        self
    }

    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// 420 unless set, and never wider than the window.
    pub fn width(mut self, width: Pixels) -> Self {
        self.width = width;
        self
    }

    /// Adds a button to the footer; buttons line up on the right in the
    /// order they are added.
    pub fn button(mut self, button: Button) -> Self {
        self.buttons.push(button);
        self
    }

    /// The field to begin with, for a dialog that is filled in.
    pub fn begin_with(mut self, field: &Entity<InputState>, cx: &App) -> Self {
        self.first = Some(field.focus_handle(cx));
        self
    }

    /// Whether it can be closed without one of its buttons: with the cross, by
    /// a press on the scrim, with Esc. On by default.
    pub fn dismissible(mut self, dismissible: bool) -> Self {
        self.dismissible = dismissible;
        self
    }

    /// Called when the dialog asks to close.
    pub fn on_close(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(handler));
        self
    }
}

impl ParentElement for Dialog {
    /// Children make up the body, between the description and the buttons. It
    /// scrolls when the window is too low for all of it.
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.body.extend(elements);
    }
}

impl RenderOnce for Dialog {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let main_focus = focus_of(&child_id(&self.id, "main"), window, cx);
        let main = self.buttons.iter().rposition(Button::is_main);
        let confirm = main.and_then(|main| self.buttons[main].handler());
        let first = self.first.take().or(main.map(|_| main_focus.clone()));
        let focus = hold_focus(&self.id, self.open, first, window, cx);
        let shown = shown(&self.id, self.open, motion::grow(), window, cx);

        let (open, dismissible, title) = (self.open, self.dismissible, self.title.clone());
        // Out of the flow, so an empty dialog takes no room or gap; the id
        // keeps the ids inside apart from those of sibling dialogs.
        let mut root = div().id(self.id.clone()).absolute();
        if let Some(Shown { opacity, grown }) = shown {
            let scroll = window
                .use_keyed_state(child_id(&self.id, "scroll"), cx, |_, _| ScrollHandle::new())
                .read(cx)
                .clone();
            let theme = cx.theme();
            let viewport = window.viewport_size();
            let close = self.on_close.clone().filter(|_| dismissible);
            let press_close = close.clone();
            let scrim = div()
                .id("dialog-scrim")
                .absolute()
                .inset_0()
                .bg(theme.scrim)
                .opacity(opacity)
                // Nothing under the scrim takes the pointer, scrolling included.
                .occlude()
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    if let Some(close) = &press_close {
                        close(window, cx);
                    }
                });

            let cross = close.clone().map(|close| {
                IconButton::new("dialog-close", IconName::X)
                    .size(px(28.))
                    .icon_size(px(16.))
                    .tooltip(text::close())
                    .on_click(move |_, window, cx| close(window, cx))
            });
            let header = div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(12.))
                .pt(px(16.))
                .pl(px(20.))
                .pr(px(12.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(cx.theme().text_of(16.))
                        .line_height(px(28.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(self.title.clone()),
                )
                .children(cross);
            let body = div()
                .relative()
                .min_h_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .id("dialog-body")
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&scroll)
                        .pt(px(10.))
                        .px(px(20.))
                        .pb(px(20.))
                        .flex()
                        .flex_col()
                        .gap(px(14.))
                        .children(self.description.clone().map(|description| {
                            div()
                                .flex_none()
                                .line_height(relative(1.6))
                                .text_color(theme.text_secondary)
                                .child(description)
                        }))
                        .children(self.body),
                )
                .child(Scrollbar::vertical(&scroll));
            let buttons = (!self.buttons.is_empty()).then(|| {
                let buttons = self.buttons.into_iter().enumerate().map(|(index, button)| {
                    let button = button.min_width(px(72.));
                    if Some(index) == main {
                        button.focus(&main_focus)
                    } else {
                        button
                    }
                });
                div()
                    .flex_none()
                    .px(px(20.))
                    .pb(px(18.))
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .children(buttons)
            });
            let panel = div()
                .id("dialog-panel")
                // Presses on the panel stay off the scrim.
                .occlude()
                .relative()
                .w(self.width.min(viewport.width - px(AROUND.0)))
                .max_h(viewport.height - px(AROUND.1))
                .flex()
                .flex_col()
                .rounded(theme.radius_xl)
                .border_1()
                .border_color(theme.border)
                .font(theme.font())
                .text_size(theme.text_body)
                .text_color(theme.text)
                .child(header)
                .child(body)
                .children(buttons);
            let panel = with_effect(
                panel,
                Glass::small(theme.radius_xl)
                    .backing(0.72)
                    .effect(theme)
                    .opacity(opacity)
                    .scale(0.94 + 0.06 * grown),
            );

            // Above the scrim, so the window can still be moved and closed.
            let title_bar = window_controls::title_bar_overlay(window, cx);
            let parts = [
                Some(scrim.into_any_element()),
                title_bar.map(IntoElement::into_any_element),
                Some(panel.into_any_element()),
            ];
            let parts = parts.into_iter().flatten();
            root = root.child(if open {
                let mut dialog = gpui_base::Dialog::new(cx)
                    .focus_handle(focus)
                    .accessibility_label(self.title.clone())
                    .on_open_change(move |open, _, window, cx| {
                        if !open && let Some(close) = &close {
                            close(window, cx);
                        }
                    })
                    // Focused buttons keep Enter for themselves.
                    .on_ok(move |event, window, cx| {
                        if let Some(confirm) = &confirm {
                            confirm(event, window, cx);
                        }
                        false
                    })
                    .children(parts);
                if let Some(description) = self.description {
                    dialog = dialog.accessibility_description(description);
                }
                dialog.into_any_element()
            } else {
                parting(parts, window)
            });
        }

        self.usage
            .props(|| format!("open={open} dismissible={dismissible}"))
            .text(|| title)
            .tag(root)
    }
}

/// A dialog that asks whether to go ahead: a title, a description, a cancel
/// and a confirm button. The owner holds whether it is open.
#[derive(IntoElement)]
pub struct ConfirmDialog {
    id: ElementId,
    open: bool,
    title: SharedString,
    description: Option<SharedString>,
    confirm_label: SharedString,
    cancel_label: SharedString,
    danger: bool,
    on_confirm: Option<Handler>,
    on_close: Option<Handler>,
    usage: ComponentUse,
}

impl ConfirmDialog {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, open: bool) -> Self {
        Self {
            id: id.into(),
            open,
            title: SharedString::default(),
            description: None,
            confirm_label: text::confirm().into(),
            cancel_label: text::cancel().into(),
            danger: false,
            on_confirm: None,
            on_close: None,
            usage: ComponentUse::new(&CONFIRM_DIALOG),
        }
    }

    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = title.into();
        self
    }

    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// `确定` unless set.
    pub fn confirm_label(mut self, label: impl Into<SharedString>) -> Self {
        self.confirm_label = label.into();
        self
    }

    /// `取消` unless set.
    pub fn cancel_label(mut self, label: impl Into<SharedString>) -> Self {
        self.cancel_label = label.into();
        self
    }

    /// For actions that destroy something: the confirm button turns red.
    pub fn danger(mut self, danger: bool) -> Self {
        self.danger = danger;
        self
    }

    /// Called when the user confirms, before `on_close`.
    pub fn on_confirm(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_confirm = Some(Rc::new(handler));
        self
    }

    /// Called whenever the dialog closes, confirmed or not.
    pub fn on_close(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for ConfirmDialog {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let run = |handlers: Vec<Option<Handler>>| {
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                for handler in handlers.iter().flatten() {
                    handler(window, cx);
                }
            }
        };
        let cancel = Button::new("dialog-cancel", self.cancel_label)
            .on_click(run(vec![self.on_close.clone()]));
        let confirm = Button::new("dialog-confirm", self.confirm_label.clone())
            .variant(if self.danger {
                ButtonVariant::Danger
            } else {
                ButtonVariant::Primary
            })
            .on_click(run(vec![self.on_confirm, self.on_close.clone()]));

        let mut dialog = Dialog::new(self.id, self.open)
            .title(self.title.clone())
            .width(px(380.))
            .button(cancel)
            .button(confirm);
        dialog.on_close = self.on_close;
        dialog.description = self.description;

        let (open, danger, title) = (self.open, self.danger, self.title);
        self.usage
            .props(|| format!("open={open} danger={danger}"))
            .text(|| title)
            .tag(dialog)
    }
}
