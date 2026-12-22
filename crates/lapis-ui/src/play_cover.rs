use std::rc::Rc;

use gpui::{
    App, ElementId, IntoElement, MouseButton, Pixels, RenderOnce, SharedString, Window, black, div,
    prelude::*, px, white,
};

use crate::focus::{focus_of, is_reached};
use crate::press::{ClickHandler, Manner};
use crate::text::parts as text;
use crate::{Cover, CoverArt, Icon, IconName, Levels};

/// The picture of something that can be played. Under the pointer it plays it;
/// the bars that say that it plays lie on it otherwise.
#[derive(IntoElement)]
pub(crate) struct PlayCover {
    art: CoverArt,
    side: Pixels,
    radius: Pixels,
    group: &'static str,
    /// How large the sign of the button and the bars are.
    signs: (f32, f32),
    is_greyed: bool,
    look: (IconName, SharedString),
    playing: Option<bool>,
    in_table: bool,
    on_play: Option<ClickHandler>,
}

/// What the button that plays something looks like, and what it says.
pub(crate) fn play_look(
    blocked: Option<&SharedString>,
    playing: Option<bool>,
) -> (IconName, SharedString) {
    match (blocked, playing) {
        (Some(why), _) => (IconName::Ban, why.clone()),
        (None, Some(true)) => (IconName::PauseFilled, text::pause().into()),
        _ => (IconName::PlayFilled, text::play().into()),
    }
}

impl PlayCover {
    /// The button is there while the pointer is over `group`. `blocked` is why
    /// it does not play; `playing` whether the current one, which this is,
    /// moves.
    pub fn new(
        art: CoverArt,
        side: Pixels,
        radius: Pixels,
        group: &'static str,
        blocked: Option<&SharedString>,
        playing: Option<bool>,
    ) -> Self {
        Self {
            art,
            side,
            radius,
            group,
            signs: (15., 14.),
            is_greyed: blocked.is_some(),
            look: play_look(blocked, playing),
            playing,
            in_table: false,
            on_play: None,
        }
    }

    pub fn signs(mut self, button: f32, bars: f32) -> Self {
        self.signs = (button, bars);
        self
    }

    /// As faint as if it could not be played.
    pub fn greyed(mut self, greyed: bool) -> Self {
        self.is_greyed |= greyed;
        self
    }

    /// The rows around it are pressed, dragged and gone through with the keys
    /// as a whole.
    pub fn in_table(mut self) -> Self {
        self.in_table = true;
        self
    }

    pub fn on_play(mut self, on_play: Option<ClickHandler>) -> Self {
        self.on_play = on_play;
        self
    }
}

impl RenderOnce for PlayCover {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (group, radius, in_table) = (self.group, self.radius, self.in_table);
        let over = || {
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded(radius)
                .bg(black().opacity(0.45))
        };
        let id = ElementId::from("play");
        let focus = focus_of(&id, window, cx);
        let is_reached = is_reached(&focus, window);
        let levels = self.playing.filter(|_| !is_reached).map(|moving| {
            over()
                .group_hover(group, |style| style.invisible())
                .child(Levels::new(px(self.signs.1), white(), moving))
        });
        let play = self.on_play.map(|on_play| {
            let (icon, tip) = self.look;
            let button = gpui_base::Button::new(id.clone())
                .size_full()
                .cursor_pointer()
                .accessibility_label(tip.clone())
                .when(!in_table, |button| {
                    button.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                })
                .child(Icon::new(icon).size(px(self.signs.0)).color(white()));
            let manner = Manner {
                tooltip: Some(tip),
                focus: Some(focus),
                on_click: Some(Rc::new(move |event, window, cx| {
                    cx.stop_propagation();
                    on_play(event, window, cx);
                })),
                ..Manner::default()
            };
            let button = manner.apply(&id, button, None, radius, window, cx);
            over()
                .map(|over| match (is_reached, in_table) {
                    (true, _) => over,
                    // What is not drawn cannot be reached with the keys.
                    (_, true) => over.invisible().group_hover(group, |style| style.visible()),
                    (_, false) => over
                        .opacity(0.)
                        .group_hover(group, |style| style.opacity(1.)),
                })
                .child(button)
        });
        let cover = Cover::new(self.art, self.side).radius(radius);
        div()
            .relative()
            .flex_none()
            .child(
                div()
                    .when(self.is_greyed, |it| it.opacity(0.4))
                    .child(cover),
            )
            .children(levels)
            .children(play)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gpui::{Context, KeyUpEvent, Keystroke, Render, TestAppContext};

    use super::*;
    use crate::{EpisodeRow, Looks, PlaceCard, PlaceSize, SongRow};

    struct Page(Rc<Cell<usize>>);

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let play = || {
                let played = self.0.clone();
                move |_: &_, _: &mut _, _: &mut _| played.set(played.get() + 1)
            };
            div()
                .size_full()
                .child(SongRow::new("song", "A song").on_play(play()))
                .child(
                    EpisodeRow::new("episode", "An episode")
                        .cover(1)
                        .on_play(play()),
                )
                .child(PlaceCard::new("place", 1, PlaceSize::Other, "First").on_play(play()))
        }
    }

    #[gpui::test]
    fn what_plays_from_its_cover_plays_with_the_keys_too(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init(cx, Looks::default()));
        let played = Rc::new(Cell::new(0));
        let (_, cx) = cx.add_window_view(|_, _| Page(played.clone()));
        cx.run_until_parked();
        for expected in 1..=3 {
            cx.update(|window, cx| window.focus_next(cx));
            cx.run_until_parked();
            cx.simulate_keystrokes("enter");
            cx.simulate_event(KeyUpEvent {
                keystroke: Keystroke::parse("enter").expect("a key"),
            });
            assert_eq!(played.get(), expected);
        }
    }
}
