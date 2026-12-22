//! Who has the keys while the page covers the rest of the window.

use gpui::{App, FocusHandle, Window};

/// Takes the focus from what gets covered, and gives it back.
pub struct Hold {
    focus: FocusHandle,
    before: Option<FocusHandle>,
    is_held: bool,
}

impl Hold {
    pub fn new(cx: &App) -> Self {
        Self {
            focus: cx.focus_handle(),
            before: None,
            is_held: false,
        }
    }

    /// For what covers: a press on nothing in particular there comes to it.
    pub fn focus(&self) -> &FocusHandle {
        &self.focus
    }

    /// Call when it is drawn, before anything of it is.
    pub fn follow(&mut self, covers: bool, window: &mut Window, cx: &mut App) {
        if std::mem::replace(&mut self.is_held, covers) == covers {
            return;
        }
        if covers {
            self.before = window.focused(cx);
            self.focus.focus(window, cx);
        } else if let Some(before) = self.before.take()
            // Unless something else has asked for it since.
            && self.focus.contains_focused(window, cx)
        {
            before.focus(window, cx);
        }
    }
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use gpui::{
        Context, InteractiveElement, IntoElement, ParentElement, Render, Styled, TestAppContext,
        VisualTestContext, div,
    };

    use super::*;

    /// A list and a field, and something that can cover them.
    struct Covered {
        list: FocusHandle,
        field: FocusHandle,
        button: FocusHandle,
        hold: Hold,
        covers: bool,
        heard: Rc<RefCell<Vec<&'static str>>>,
    }

    impl Render for Covered {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.hold.follow(self.covers, window, cx);
            let heard = &self.heard;
            let hears = |name: &'static str| {
                let heard = heard.clone();
                move |_: &gpui::KeyDownEvent, _: &mut Window, _: &mut App| {
                    heard.borrow_mut().push(name);
                }
            };
            let page = self.covers.then(|| {
                div()
                    .track_focus(self.hold.focus())
                    .on_key_down(hears("page"))
                    .child(div().size_4().track_focus(&self.button))
            });
            div()
                .size_full()
                .child(
                    div()
                        .size_4()
                        .track_focus(&self.list)
                        .on_key_down(hears("list")),
                )
                .child(
                    div()
                        .size_4()
                        .track_focus(&self.field)
                        .on_key_down(hears("field")),
                )
                .children(page)
        }
    }

    fn press(cx: &mut VisualTestContext, view: &gpui::Entity<Covered>) -> Vec<&'static str> {
        cx.simulate_keystrokes("down");
        view.update(cx, |this, _| this.heard.take())
    }

    #[gpui::test]
    fn what_is_covered_hears_no_keys_until_it_is_seen_again(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|window, cx| {
            let list = cx.focus_handle();
            list.focus(window, cx);
            Covered {
                list,
                field: cx.focus_handle(),
                button: cx.focus_handle(),
                hold: Hold::new(cx),
                covers: false,
                heard: Rc::default(),
            }
        });
        let cover = |cx: &mut VisualTestContext, covers: bool| {
            view.update(cx, |this, cx| {
                this.covers = covers;
                cx.notify();
            });
            cx.run_until_parked();
        };
        assert_eq!(press(cx, &view), ["list"]);
        cover(cx, true);
        assert_eq!(press(cx, &view), ["page"]);
        // From a button of the page the way back is the same.
        view.update_in(cx, |this, window, cx| this.button.focus(window, cx));
        cover(cx, false);
        assert_eq!(press(cx, &view), ["list"]);
        cover(cx, true);
        view.update_in(cx, |this, window, cx| this.field.focus(window, cx));
        cover(cx, false);
        assert_eq!(press(cx, &view), ["field"]);
    }
}
