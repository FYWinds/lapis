//! Keyboard focus while the page covers the rest of the window.

use gpui::{App, FocusHandle, Window};

/// Takes the focus from the covered elements and restores it afterwards.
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

    /// Returns the handle for the covering element. A click on an empty area of
    /// that element focuses it.
    pub fn focus(&self) -> &FocusHandle {
        &self.focus
    }

    /// Call this during rendering, before any content of the covering element
    /// is rendered.
    pub fn follow(&mut self, covers: bool, window: &mut Window, cx: &mut App) {
        if std::mem::replace(&mut self.is_held, covers) == covers {
            return;
        }
        if covers {
            self.before = window.focused(cx);
            self.focus.focus(window, cx);
        } else if let Some(before) = self.before.take()
            // Unless something else has taken the focus in the meantime.
            && self.focus.contains_focused(window, cx)
        {
            before.focus(window, cx);
        }
    }
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use gpui::{
        Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, TestAppContext,
        VisualTestContext, div,
    };

    use super::*;

    /// A list and a text field, and a page that can cover them.
    struct Covered {
        list: FocusHandle,
        field: FocusHandle,
        hold: Hold,
        covers: bool,
    }

    impl Render for Covered {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.hold.follow(self.covers, window, cx);
            let page = (self.covers).then(|| div().track_focus(self.hold.focus()));
            div()
                .child(div().track_focus(&self.list))
                .child(div().track_focus(&self.field))
                .children(page)
        }
    }

    #[gpui::test]
    fn what_is_covered_has_no_keys_until_it_is_seen_again(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|window, cx| {
            let list = cx.focus_handle();
            list.focus(window, cx);
            Covered {
                list,
                field: cx.focus_handle(),
                hold: Hold::new(cx),
                covers: false,
            }
        });
        let (list, field, page) = view.read_with(cx, |it, _| {
            (it.list.clone(), it.field.clone(), it.hold.focus().clone())
        });
        let cover = |covers: bool, cx: &mut VisualTestContext| {
            view.update(cx, |this, cx| {
                this.covers = covers;
                cx.notify();
            });
            cx.run_until_parked();
            cx.update(|window, cx| window.focused(cx))
        };
        assert_eq!(cover(true, cx), Some(page));
        assert_eq!(cover(false, cx), Some(list));
        cover(true, cx);
        cx.update(|window, cx| field.focus(window, cx));
        assert_eq!(cover(false, cx), Some(field));
    }
}
