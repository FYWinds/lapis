//! Behavior shared by all controls that can be pressed.

use std::rc::Rc;

use gpui::{
    App, ClickEvent, CursorStyle, ElementId, FocusHandle, Hsla, IntoElement, Pixels, SharedString,
    Window, prelude::*,
};

use crate::floating::{self, TipAnchor};
use crate::focus::{PRESSED, focus_of, focus_ring};

pub(crate) type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
/// Runs an action and returns a message about its result.
type Act = Rc<dyn Fn(&mut Window, &mut App) -> Option<SharedString>>;
type HoverHandler = Rc<dyn Fn(bool, &mut Window, &mut App)>;

/// Opacity of a locked control.
const LOCKED: f32 = 0.4;

/// Background of a button while the pointer is over it.
pub(crate) struct Under {
    hover: Hsla,
    pressed: Hsla,
    points: bool,
}

impl Under {
    pub fn new(hover: Hsla, pressed: Hsla) -> Self {
        Self {
            hover,
            pressed,
            points: false,
        }
    }

    /// Shows the hand cursor.
    pub fn pointing(mut self) -> Self {
        self.points = true;
        self
    }
}

/// The focus ring, tooltip and click behavior of a button.
#[derive(Default)]
pub(crate) struct Manner {
    pub tooltip: Option<SharedString>,
    pub locked: Option<SharedString>,
    pub held: bool,
    pub disabled: bool,
    pub anchor: Option<TipAnchor>,
    pub focus: Option<FocusHandle>,
    pub on_click: Option<ClickHandler>,
    /// Runs after `on_click`. The returned message is shown for a moment.
    pub act: Option<Act>,
    pub on_hover: Option<HoverHandler>,
}

impl Manner {
    /// For a control that only needs a click handler.
    pub fn of(on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        Self {
            on_click: Some(Rc::new(on_click)),
            ..Self::default()
        }
    }

    /// Whether a click runs the action of the button.
    pub fn is_live(&self) -> bool {
        !self.disabled && self.locked.is_none()
    }

    /// Without `under`, the button has to style its own hover state.
    pub fn apply(
        self,
        id: &ElementId,
        button: gpui_base::Button,
        under: Option<Under>,
        radius: Pixels,
        window: &mut Window,
        cx: &mut App,
    ) -> impl IntoElement + use<> {
        let is_live = self.is_live();
        let focus = self.focus.unwrap_or_else(|| focus_of(id, window, cx));
        let anchor = self.anchor.unwrap_or_default();
        let mut button = button
            .relative()
            .track_focus(&focus)
            .key_context(PRESSED)
            // Surrounding elements may have bindings for these keys as well.
            .on_key_down(|event, _, cx| {
                let key = &event.keystroke;
                if matches!(&*key.key, "space" | "enter") && !key.modifiers.modified() {
                    cx.stop_propagation();
                }
            })
            .disabled(self.disabled)
            .children(focus_ring(&focus, radius, window, cx));
        if self.locked.is_some() {
            button = button.opacity(LOCKED).cursor(CursorStyle::Arrow);
        } else if let Some(Under {
            hover,
            pressed,
            points,
        }) = under
        {
            button = button
                .when(points && is_live, |button| button.cursor_pointer())
                .hover(move |style| style.bg(hover))
                .active(move |style| style.bg(pressed));
        }
        let tip = self.locked.clone().or(self.tooltip);
        let tip = tip.filter(|_| !self.held && !self.disabled);
        let own_tip = tip.is_some().then(|| id.clone());
        let on_hover = self.on_hover;
        if tip.is_some() || on_hover.is_some() {
            let (id, at) = (id.clone(), anchor.clone());
            button = button.on_hover(move |hovered, window, cx| {
                if let Some(on_hover) = &on_hover {
                    on_hover(*hovered, window, cx);
                }
                if let Some(text) = &tip {
                    let text = text.clone().into();
                    floating::hover_tip(&id, at.bounds(), &text, *hovered, window, cx);
                }
            });
        }
        let (id, at) = (id.clone(), anchor.clone());
        if let Some(why) = self.locked {
            button = button.on_click(move |_, window, cx| {
                floating::flash_tip(&id, at.bounds(), why.clone(), window, cx);
            });
        } else if self.on_click.is_some() || self.act.is_some() {
            let (on_click, act) = (self.on_click, self.act);
            button = button.on_click(move |event, window, cx| {
                if let Some(on_click) = &on_click {
                    on_click(event, window, cx);
                }
                if let Some(said) = act.as_ref().and_then(|act| act(window, cx)) {
                    floating::flash_tip(&id, at.bounds(), said, window, cx);
                }
            });
        }
        floating::measured_with_tip(button, anchor.cell(), own_tip)
    }
}

/// Setters for the tooltip and behavior of a button with a `manner` field.
macro_rules! manner {
    () => {
        /// What the button does, shown in a tooltip on hover.
        pub fn tooltip(mut self, text: impl Into<gpui::SharedString>) -> Self {
            self.manner.tooltip = Some(text.into());
            self
        }

        /// Looks pressed and shows no tooltip, while its menu or popover is open.
        pub fn held(mut self, held: bool) -> Self {
            self.manner.held = held;
            self
        }

        pub fn disabled(mut self, disabled: bool) -> Self {
            self.manner.disabled = disabled;
            self
        }

        /// Disables the action for the given reason. The button is faded and
        /// its tooltip shows the reason; a click shows it immediately and does
        /// nothing else.
        pub fn locked(mut self, why: Option<gpui::SharedString>) -> Self {
            self.manner.locked = why;
            self
        }

        /// Tracks the position of the button, for [`TipAnchor::flash`].
        pub fn anchor(mut self, anchor: &crate::TipAnchor) -> Self {
            self.manner.anchor = Some(anchor.clone());
            self
        }

        /// The focus handle to use, so that the button can be focused by others.
        pub fn focus(mut self, focus: &gpui::FocusHandle) -> Self {
            self.manner.focus = Some(focus.clone());
            self
        }

        pub fn on_click(
            mut self,
            handler: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
        ) -> Self {
            self.manner.on_click = Some(std::rc::Rc::new(handler));
            self
        }
    };
}

pub(crate) use manner;

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::{Context, KeyBinding, KeyUpEvent, Keystroke, Render, TestAppContext, actions, div};

    use super::*;
    use crate::{Button, Looks, SongRow};

    actions!(press_tests, [Outside]);

    #[derive(Clone, Default)]
    struct Heard(Rc<RefCell<Vec<&'static str>>>);

    impl Heard {
        fn note<E: ?Sized>(
            &self,
            what: &'static str,
        ) -> impl Fn(&E, &mut Window, &mut App) + 'static {
            let heard = self.0.clone();
            move |_, _, _| heard.borrow_mut().push(what)
        }
    }

    struct Page {
        heard: Heard,
        focus: FocusHandle,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let heard = &self.heard;
            div()
                .size_full()
                .track_focus(&self.focus)
                .key_context("Page")
                .on_action(heard.note::<Outside>("outside"))
                .on_key_down(heard.note("a key outside"))
                .child(Button::new("button", "it").on_click(heard.note("button")))
                // Its play button is only drawn for hover and keyboard focus.
                .child(SongRow::new("song", "A song").on_play(heard.note("song")))
                .child(
                    Button::new("locked", "it")
                        .locked(Some("Why".into()))
                        .on_click(heard.note("locked")),
                )
        }
    }

    #[gpui::test]
    fn the_space_bar_is_for_the_button_that_has_the_focus(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init(cx, Looks::default());
            cx.bind_keys([KeyBinding::new("space", Outside, Some("Page"))]);
        });
        let heard = Heard::default();
        let (page, cx) = cx.add_window_view(|_, cx| Page {
            heard: heard.clone(),
            focus: cx.focus_handle(),
        });
        page.update_in(cx, |page, window, cx| window.focus(&page.focus, cx));
        cx.run_until_parked();
        for expected in [&["button"][..], &["song"], &[]] {
            cx.update(|window, cx| window.focus_next(cx));
            cx.run_until_parked();
            cx.simulate_keystrokes("space");
            cx.simulate_event(KeyUpEvent {
                keystroke: Keystroke::parse("space").expect("valid keystroke"),
            });
            assert_eq!(heard.0.take(), expected);
        }
    }
}
