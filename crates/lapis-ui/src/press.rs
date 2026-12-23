//! What everything one presses does the same, whatever it looks like.

use std::rc::Rc;

use gpui::{
    App, ClickEvent, CursorStyle, ElementId, FocusHandle, Hsla, IntoElement, Pixels, SharedString,
    Window, prelude::*,
};

use crate::floating::{self, TipAnchor};
use crate::focus::{PRESSED, focus_of, focus_ring};

pub(crate) type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
/// Does it, and says what it did.
type Act = Rc<dyn Fn(&mut Window, &mut App) -> Option<SharedString>>;
type HoverHandler = Rc<dyn Fn(bool, &mut Window, &mut App)>;

/// How faded a control is that has a reason to do nothing.
const LOCKED: f32 = 0.4;

/// What a button lies on while the pointer is over it.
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

    /// The pointer becomes a hand over it.
    pub fn pointing(mut self) -> Self {
        self.points = true;
        self
    }
}

/// The ring of the focus, what a button says about itself, and what a click
/// does.
#[derive(Default)]
pub(crate) struct Manner {
    pub tooltip: Option<SharedString>,
    pub locked: Option<SharedString>,
    pub held: bool,
    pub disabled: bool,
    pub anchor: Option<TipAnchor>,
    pub focus: Option<FocusHandle>,
    pub on_click: Option<ClickHandler>,
    /// Done after that. What it returns is said for a moment.
    pub act: Option<Act>,
    pub on_hover: Option<HoverHandler>,
}

impl Manner {
    /// Of something that is only clicked.
    pub fn of(on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        Self {
            on_click: Some(Rc::new(on_click)),
            ..Self::default()
        }
    }

    /// Whether a click does what the button is for.
    pub fn is_live(&self) -> bool {
        !self.disabled && self.locked.is_none()
    }

    /// Without `under` the button looks after itself under the pointer.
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
            // Whatever it is in may have a use for them as well.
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

/// The setters of what a button says and does, for one with a `manner`.
macro_rules! manner {
    () => {
        /// What the button does, shown when the pointer rests on it.
        pub fn tooltip(mut self, text: impl Into<gpui::SharedString>) -> Self {
            self.manner.tooltip = Some(text.into());
            self
        }

        /// Looks pressed and says nothing, while what it opened is showing.
        pub fn held(mut self, held: bool) -> Self {
            self.manner.held = held;
            self
        }

        pub fn disabled(mut self, disabled: bool) -> Self {
            self.manner.disabled = disabled;
            self
        }

        /// There is a reason why it does nothing now. It is faded then, and
        /// says the reason instead of what it is for; a click says it at once
        /// and does nothing else.
        pub fn locked(mut self, why: Option<gpui::SharedString>) -> Self {
            self.manner.locked = why;
            self
        }

        /// Where it stands, to have it say something with [`TipAnchor::flash`].
        pub fn anchor(mut self, anchor: &crate::TipAnchor) -> Self {
            self.manner.anchor = Some(anchor.clone());
            self
        }

        /// The focus it has, for whoever wants to put it there.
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

    use gpui::{
        AnyElement, Context, KeyBinding, KeyUpEvent, Keystroke, Render, TestAppContext, actions,
        div,
    };

    use super::*;
    use crate::{
        BarButton, Button, CapsuleButton, Chip, IconButton, IconName, LargeButton, LikeButton,
        Looks, PlayButton, Trouble, TroubleLine,
    };

    actions!(press_tests, [Outside]);

    type Heard = Rc<RefCell<Vec<&'static str>>>;

    struct Page {
        make: fn(Heard) -> AnyElement,
        heard: Heard,
        focus: FocusHandle,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let (heard, keys) = (self.heard.clone(), self.heard.clone());
            div()
                .size_full()
                .track_focus(&self.focus)
                .key_context("Page")
                .on_action(move |_: &Outside, _, _| heard.borrow_mut().push("outside"))
                .on_key_down(move |_, _, _| keys.borrow_mut().push("a key outside"))
                .child((self.make)(self.heard.clone()))
        }
    }

    #[gpui::test]
    fn the_space_bar_is_for_the_button_that_has_the_focus(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init(cx, Looks::default());
            cx.bind_keys([KeyBinding::new("space", Outside, Some("Page"))]);
        });
        macro_rules! clicked {
            ($button:expr) => {
                |heard: Heard| {
                    $button
                        .on_click(move |_, _, _| heard.borrow_mut().push("button"))
                        .into_any_element()
                }
            };
        }
        let all: [fn(Heard) -> AnyElement; 9] = [
            clicked!(Button::new("it", "it")),
            clicked!(IconButton::new("it", IconName::X)),
            clicked!(LargeButton::new("it", IconName::X)),
            clicked!(BarButton::new("it", IconName::X)),
            clicked!(CapsuleButton::new("it", IconName::X, "it")),
            clicked!(Chip::new("it", "it")),
            |heard| {
                PlayButton::new("it", 38., move |_, _, _| heard.borrow_mut().push("button"))
                    .shown(false)
                    .into_any_element()
            },
            |heard| {
                let retry = Rc::new(move |_: &mut Window, _: &mut App| {
                    heard.borrow_mut().push("button");
                });
                let (icon, text) = (IconName::X, "It failed".into());
                TroubleLine(Trouble { icon, text, retry }).into_any_element()
            },
            |heard| {
                LikeButton::new("it", 1, false, move |_, _| {
                    heard.borrow_mut().push("button");
                    None
                })
                .into_any_element()
            },
        ];
        for (at, make) in all.into_iter().enumerate() {
            let heard = Heard::default();
            let (page, cx) = cx.add_window_view(|_, cx| Page {
                make,
                heard: heard.clone(),
                focus: cx.focus_handle(),
            });
            page.update_in(cx, |page, window, cx| window.focus(&page.focus, cx));
            cx.run_until_parked();
            cx.update(|window, cx| window.focus_next(cx));
            cx.run_until_parked();
            cx.simulate_keystrokes("space");
            cx.simulate_event(KeyUpEvent {
                keystroke: Keystroke::parse("space").expect("a key"),
            });
            assert_eq!(*heard.borrow(), ["button"], "{at}");
        }
    }

    #[gpui::test]
    fn a_locked_button_does_nothing_but_say_why(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init(cx, Looks::default()));
        let heard = Heard::default();
        let (page, cx) = cx.add_window_view(|_, cx| Page {
            make: |heard| {
                BarButton::new("it", IconName::X)
                    .locked(Some("Why".into()))
                    .on_click(move |_, _, _| heard.borrow_mut().push("button"))
                    .into_any_element()
            },
            heard: heard.clone(),
            focus: cx.focus_handle(),
        });
        cx.run_until_parked();
        cx.simulate_click(
            gpui::point(gpui::px(10.), gpui::px(10.)),
            Default::default(),
        );
        assert!(heard.borrow().is_empty());
        let said = page.update_in(cx, |_, window, cx| floating::tip_text(window, cx));
        assert_eq!(said.as_deref(), Some("Why"));
    }
}
