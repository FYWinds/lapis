use std::rc::Rc;

use gpui::{
    App, ElementId, IntoElement, MouseButton, MouseDownEvent, Pixels, RenderOnce, SharedString,
    Window, black, div, prelude::*, px, white,
};

use crate::focus::{focus_of, is_reached};
use crate::press::{ClickHandler, Manner};
use crate::text::parts as text;
use crate::{Cover, CoverArt, Icon, IconName, Levels, Spinner, tipped};

/// The cover of a playable item. Shows a play button on hover, and otherwise
/// the level bars if the item is the current one.
#[derive(IntoElement)]
pub(crate) struct PlayCover {
    art: CoverArt,
    side: Pixels,
    radius: Pixels,
    group: &'static str,
    /// Size of the play icon and of the level bars.
    signs: (f32, f32),
    is_greyed: bool,
    look: (IconName, SharedString),
    playing: Option<bool>,
    in_table: bool,
    /// Set while the track is previewed; `false` while it is loading.
    previewing: Option<bool>,
    on_play: Option<ClickHandler>,
    on_hold: Option<PressHandler>,
}

pub(crate) type PressHandler = Box<dyn Fn(&MouseDownEvent, &mut Window, &mut App) + 'static>;

/// Icon and tooltip of a play button.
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
    /// The button is visible while the pointer is over `group`. `blocked` is
    /// the reason the item cannot be played. `playing` is only set for the
    /// current item, and is `false` while playback is paused.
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
            previewing: None,
            on_play: None,
            on_hold: None,
        }
    }

    pub fn signs(mut self, button: f32, bars: f32) -> Self {
        self.signs = (button, bars);
        self
    }

    /// Fades the cover as if it could not be played.
    pub fn greyed(mut self, greyed: bool) -> Self {
        self.is_greyed |= greyed;
        self
    }

    /// For a cover in a table, where the rows handle presses, dragging and
    /// keyboard navigation.
    pub fn in_table(mut self) -> Self {
        self.in_table = true;
        self
    }

    pub fn previewing(mut self, previewing: Option<bool>) -> Self {
        self.previewing = previewing;
        self
    }

    /// Called when the cover is pressed, for a song that plays while it is held.
    pub fn on_hold(mut self, on_hold: Option<PressHandler>) -> Self {
        self.on_hold = on_hold;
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
        let color = white();
        let preview = self.previewing.map(|is_playing| {
            over().child(if is_playing {
                Levels::new(px(self.signs.1), color, true).into_any_element()
            } else {
                Spinner::new(px(self.signs.0), color).into_any_element()
            })
        });
        let can_hold = self.on_hold.is_some();
        let id = ElementId::from("play");
        let focus = focus_of(&id, window, cx);
        let is_reached = is_reached(&focus, window);
        let is_playing = self.playing.filter(|_| !is_reached && preview.is_none());
        let levels = is_playing.map(|moving| {
            over()
                .group_hover(group, |style| style.invisible())
                .child(Levels::new(px(self.signs.1), white(), moving))
        });
        let play = self.on_play.filter(|_| preview.is_none()).map(|on_play| {
            let (icon, tip) = self.look;
            let tip = if can_hold && icon == IconName::PlayFilled {
                text::play_or_preview().into()
            } else {
                tip
            };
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
                    // The keyboard skips invisible elements.
                    (_, true) => over.invisible().group_hover(group, |style| style.visible()),
                    (_, false) => over
                        .opacity(0.)
                        .group_hover(group, |style| style.opacity(1.)),
                })
                .child(button)
        });
        let cover = Cover::new(self.art, self.side).radius(radius);
        let has_tip = can_hold && play.is_none() && preview.is_none();
        let cover = div()
            .relative()
            .flex_none()
            .child(
                div()
                    .when(self.is_greyed, |it| it.opacity(0.4))
                    .child(cover),
            )
            .children(levels)
            .children(play)
            .children(preview)
            .when_some(self.on_hold, |cover, on_hold| {
                cover.on_mouse_down(MouseButton::Left, on_hold)
            });
        if has_tip {
            tipped("hold", text::hold_to_preview(), cover).into_any_element()
        } else {
            cover.into_any_element()
        }
    }
}
