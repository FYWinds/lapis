use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, ClickEvent, ElementId, FocusHandle, FontWeight, IntoElement, MouseButton,
    ParentElement, RenderOnce, SharedString, Window, div, prelude::*, px, with_effect,
};
use gpui_base::Presence;

use crate::{
    ActiveTheme, Button, ButtonVariant, ComponentMeta, ComponentUse, Glass, IconButton, IconName,
    component_meta, motion,
};

static DIALOG: ComponentMeta = component_meta!("Dialog");
static CONFIRM_DIALOG: ComponentMeta = component_meta!("ConfirmDialog");

type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

fn child_id(id: &ElementId, name: &'static str) -> ElementId {
    ElementId::NamedChild(Arc::new(id.clone()), name.into())
}

/// Where focus goes while a dialog is open and where it returns afterwards.
struct DialogFocus {
    handle: FocusHandle,
    restore: Option<FocusHandle>,
    open: bool,
}

/// A modal panel centred in the window over a scrim. The owner holds whether
/// it is open and closes it from `on_close`.
#[derive(IntoElement)]
pub struct Dialog {
    id: ElementId,
    open: bool,
    title: SharedString,
    description: Option<SharedString>,
    body: Vec<AnyElement>,
    buttons: Vec<AnyElement>,
    dismissible: bool,
    close_button: bool,
    on_close: Option<Handler>,
    /// What Enter does; nothing when unset.
    on_enter: Option<Handler>,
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
            body: Vec::new(),
            buttons: Vec::new(),
            dismissible: true,
            close_button: true,
            on_close: None,
            on_enter: None,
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

    /// Adds a button to the footer; buttons line up on the right in the
    /// order they are added.
    pub fn button(mut self, button: Button) -> Self {
        self.buttons.push(button.into_any_element());
        self
    }

    /// Whether a press on the scrim closes the dialog. On by default.
    pub fn dismissible(mut self, dismissible: bool) -> Self {
        self.dismissible = dismissible;
        self
    }

    /// Called when the dialog asks to close: Esc, the close button, or a
    /// press on the scrim.
    pub fn on_close(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(handler));
        self
    }

    /// Moves focus in on opening and back to where it was on closing.
    fn move_focus(&self, window: &mut Window, cx: &mut App) -> FocusHandle {
        let state = window.use_keyed_state(child_id(&self.id, "focus"), cx, |_, cx| DialogFocus {
            handle: cx.focus_handle(),
            restore: None,
            open: false,
        });
        let (handle, was_open) = {
            let state = state.read(cx);
            (state.handle.clone(), state.open)
        };
        if self.open && !was_open {
            let restore = window.focused(cx);
            state.update(cx, |state, _| {
                state.open = true;
                state.restore = restore;
            });
            let handle = handle.clone();
            window.defer(cx, move |window, cx| window.focus(&handle, cx));
        } else if !self.open && was_open {
            let restore = state.update(cx, |state, _| {
                state.open = false;
                state.restore.take()
            });
            if let Some(restore) = restore {
                window.defer(cx, move |window, cx| window.focus(&restore, cx));
            }
        }
        handle
    }
}

impl ParentElement for Dialog {
    /// Children make up the body, between the description and the buttons.
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.body.extend(elements);
    }
}

impl RenderOnce for Dialog {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = self.move_focus(window, cx);
        let shown = Presence::new(child_id(&self.id, "presence"), self.open)
            .transition(if self.open {
                motion::enter()
            } else {
                motion::exit()
            })
            .sample(window, cx);

        let (open, dismissible, title) = (self.open, self.dismissible, self.title.clone());
        // Out of the flow, so an empty dialog takes no room or gap; the id
        // keeps the ids inside apart from those of sibling dialogs.
        let mut root = div().id(self.id.clone()).absolute();
        if shown.should_render() {
            let progress = shown.progress;
            let theme = cx.theme();
            let close = self.on_close.clone();
            let press_close = self.on_close.clone();
            let enter = self.on_enter.clone();

            let scrim = div()
                .id("dialog-scrim")
                .absolute()
                .inset_0()
                .bg(theme.scrim)
                .opacity(progress)
                // Nothing under the scrim takes the pointer, scrolling included.
                .occlude()
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    if dismissible && let Some(close) = &press_close {
                        close(window, cx);
                    }
                });

            let close_button = self.close_button.then(|| {
                let close = self.on_close.clone();
                div().absolute().top(px(14.)).right(px(14.)).child(
                    IconButton::new("dialog-close", IconName::X)
                        .size(px(28.))
                        .icon_size(px(16.))
                        .tooltip("关闭")
                        .on_click(move |_, window, cx| {
                            if let Some(close) = &close {
                                close(window, cx);
                            }
                        }),
                )
            });
            let has_close_button = close_button.is_some();
            let panel = div()
                .id("dialog-panel")
                // Presses on the panel stay off the scrim.
                .occlude()
                .relative()
                .w(px(420.))
                .max_w(window.viewport_size().width - px(48.))
                .p(px(24.))
                .flex()
                .flex_col()
                .rounded(theme.radius_xl)
                .border_1()
                .border_color(theme.border)
                .font(theme.font())
                .text_size(theme.text_body)
                .text_color(theme.text)
                .child(
                    div()
                        .when(has_close_button, |title| title.pr(px(28.)))
                        .text_size(theme.text_emphasis)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(self.title.clone()),
                )
                .children(self.description.clone().map(|description| {
                    div()
                        .mt(px(8.))
                        .text_color(theme.text_secondary)
                        .child(description)
                }))
                .when(!self.body.is_empty(), |panel| {
                    panel.child(
                        div()
                            .mt(px(20.))
                            .flex()
                            .flex_col()
                            .gap(px(12.))
                            .children(self.body),
                    )
                })
                .when(!self.buttons.is_empty(), |panel| {
                    panel.child(
                        div()
                            .mt(px(24.))
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .children(self.buttons),
                    )
                })
                .children(close_button)
                // A closing panel ignores presses.
                .when(!open, |panel| {
                    panel.child(div().absolute().inset_0().occlude())
                });

            // The scale starts close to the end: it is large.
            let panel = with_effect(
                panel,
                Glass::small(theme.radius_xl)
                    .backing(0.72)
                    .effect(theme)
                    .opacity(progress)
                    .scale(0.94 + 0.06 * progress),
            );

            // Above the scrim, so the window can still be moved and closed.
            let title_bar = crate::window_controls::title_bar_overlay(window, cx);
            let host = focus.clone();
            let mut dialog = gpui_base::Dialog::new(cx)
                .focus_handle(focus)
                .accessibility_label(self.title.clone())
                .on_open_change(move |open, _, window, cx| {
                    if !open && let Some(close) = &close {
                        close(window, cx);
                    }
                })
                // Enter runs the dialog's handler only while no control in it
                // has focus; a focused button takes Enter as a press.
                .on_ok(move |_, window, cx| match &enter {
                    Some(enter) if host.is_focused(window) => {
                        enter(window, cx);
                        true
                    }
                    _ => {
                        cx.propagate();
                        false
                    }
                })
                .child(scrim)
                .children(title_bar)
                .child(panel);
            if let Some(description) = self.description {
                dialog = dialog.accessibility_description(description);
            }
            root = root.child(dialog);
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
            confirm_label: "确定".into(),
            cancel_label: "取消".into(),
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

    /// For actions that destroy something: the confirm button turns red and
    /// Enter no longer confirms.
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
        let (on_confirm, on_close) = (self.on_confirm, self.on_close);
        let confirm: Handler = {
            let on_close = on_close.clone();
            Rc::new(move |window, cx| {
                if let Some(on_confirm) = &on_confirm {
                    on_confirm(window, cx);
                }
                if let Some(on_close) = &on_close {
                    on_close(window, cx);
                }
            })
        };
        let close = on_close.clone();
        let cancel =
            Button::new("dialog-cancel", self.cancel_label).on_click(move |_, window, cx| {
                if let Some(close) = &close {
                    close(window, cx);
                }
            });
        let confirm_click = confirm.clone();
        let on_click =
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| confirm_click(window, cx);
        let confirm_button = Button::new("dialog-confirm", self.confirm_label.clone())
            .variant(if self.danger {
                ButtonVariant::Danger
            } else {
                ButtonVariant::Primary
            })
            .on_click(on_click)
            .into_any_element();

        let mut dialog = Dialog::new(self.id, self.open).title(self.title.clone());
        dialog.close_button = false;
        dialog.on_close = on_close;
        dialog.on_enter = (!self.danger).then_some(confirm);
        dialog.buttons = vec![cancel.into_any_element(), confirm_button];
        if let Some(description) = self.description {
            dialog = dialog.description(description);
        }

        let (open, danger, title) = (self.open, self.danger, self.title);
        self.usage
            .props(|| format!("open={open} danger={danger}"))
            .text(|| title)
            .tag(dialog)
    }
}
