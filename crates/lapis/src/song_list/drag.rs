//! Reordering rows by dragging them.

use std::collections::HashSet;

use gpui::{
    AnyElement, App, Context, Entity, FontWeight, IntoElement, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, Window, canvas, deferred, div, prelude::*, px,
};
use lapis_ui::{ActiveTheme, Cover, CoverArt, Wording};

use super::SongList;
use crate::data::artwork;
use crate::text::song_list as text;
use crate::things::song_marks;

/// How far the pointer has to move before a press becomes a drag.
const START: f32 = 6.;

pub(super) struct Drag {
    /// The row under the pointer when it was pressed.
    entry: u32,
    from: Point<Pixels>,
    at: Point<Pixels>,
    /// The dragged rows. Empty until the pointer has moved far enough.
    rows: HashSet<u32>,
    /// `None` until the pointer has moved, and while it is outside the list.
    gap: Option<usize>,
}

impl Drag {
    /// The drop position, as the number of rows above it.
    pub fn gap(&self) -> Option<usize> {
        self.gap
    }
}

/// Whether the pointer has moved far enough to drag something.
pub(super) fn is_away(from: Point<Pixels>, to: Point<Pixels>) -> bool {
    let way = to - from;
    way.x.as_f32().hypot(way.y.as_f32()) >= START
}

impl SongList {
    pub(super) fn pressed(&mut self, entry: u32, event: &MouseDownEvent, cx: &mut Context<Self>) {
        let modifiers = event.modifiers;
        let can_move = self.spec.on_order.is_some()
            && self.is_plain()
            && !self.is_picking
            && self.leaving.is_none()
            && !modifiers.shift
            && !modifiers.secondary(cx);
        if can_move {
            self.drag = Some(Drag {
                entry,
                from: event.position,
                at: event.position,
                rows: HashSet::new(),
                gap: None,
            });
            cx.notify();
        }
    }

    /// The drop position with the pointer at `at`. `None` outside the list,
    /// where releasing the button cancels the drag.
    fn gap_under(&self, at: Point<Pixels>, cx: &App) -> Option<usize> {
        if !self.scroll.rows_area(cx)?.contains(&at) {
            return None;
        }
        self.scroll.gap_at(at.y)
    }

    fn dragged(&mut self, to: Point<Pixels>, cx: &mut Context<Self>) {
        let gap = self.gap_under(to, cx);
        let Some(drag) = &mut self.drag else {
            return;
        };
        drag.at = to;
        if drag.rows.is_empty() {
            if !is_away(drag.from, to) {
                return;
            }
            drag.rows = if self.picked.contains(&drag.entry) {
                self.picked.clone()
            } else {
                HashSet::from([drag.entry])
            };
            self.picked = drag.rows.clone();
            self.picks_changed(cx);
            return self.dragged(to, cx);
        }
        drag.gap = gap;
        cx.notify();
    }

    fn dropped(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        cx.notify();
        if let Some(gap) = drag.gap {
            self.drop_at(&drag.rows, gap, cx);
        }
    }
}

/// Tracks the pointer while a row is pressed, and draws the dragged rows.
pub(super) fn layer(
    list: &Entity<SongList>,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let this = list.read(cx);
    let drag = this.drag.as_ref()?;
    let (moving, resting) = (list.clone(), list.clone());
    // The pointer may be anywhere, even outside the window.
    let listen = canvas(
        |_, _, _| {},
        move |_, (), window, _| {
            window.on_mouse_event(move |event: &MouseMoveEvent, _, _, cx| {
                moving.update(cx, |list, cx| {
                    if event.dragging() {
                        list.dragged(event.position, cx);
                    } else {
                        // The button was released without a mouse-up event.
                        list.drag = None;
                        cx.notify();
                    }
                });
            });
            window.on_mouse_event(move |_: &MouseUpEvent, _, _, cx| {
                resting.update(cx, |list, cx| list.dropped(cx));
            });
        },
    )
    .absolute()
    .size(px(0.));
    if drag.rows.is_empty() {
        return Some(listen.into_any_element());
    }

    let (at, count) = (drag.at, drag.rows.len());
    let song = this.song(drag.entry, cx).cloned();
    let scroll = this.scroll.clone();
    if scroll.roll(at, cx) {
        // Scrolling changes the drop position even if the pointer is still.
        let list = list.clone();
        window.on_next_frame(move |_, cx| {
            list.update(cx, |list, cx| {
                if let Some(at) = list.drag.as_ref().map(|drag| drag.at) {
                    list.dragged(at, cx);
                }
            });
        });
    }
    let title: Wording = match &song {
        _ if count > 1 => text::dragged_songs(count).into(),
        Some(song) => song_marks::title(song, cx),
        None => text::dragged_songs(1).into(),
    };
    let cover = song.map_or(CoverArt::default(), |song| {
        artwork::cover(
            &song.album.artwork,
            artwork::seed(&song.album),
            px(24.),
            window,
            cx,
        )
    });
    let theme = cx.theme();
    let chip = div()
        .absolute()
        .left(at.x + px(12.))
        .top(at.y + px(8.))
        .h(px(36.))
        .max_w(px(260.))
        .pl(px(6.))
        .pr(px(14.))
        .flex()
        .items_center()
        .gap(px(8.))
        .text_size(theme.text_body)
        .font_weight(FontWeight::MEDIUM)
        .rounded(theme.radius_md)
        .bg(theme.floating)
        .border_1()
        .border_color(theme.border_strong)
        .shadow(theme.shadow_floating())
        .child(Cover::new(cover, px(24.)).radius(px(5.)))
        .child(div().min_w_0().truncate().child(title));
    // Keeps everything below from reacting to the pointer.
    let layer = div()
        .id("dragging")
        .absolute()
        .inset_0()
        .occlude()
        .cursor_grabbing()
        .child(listen)
        .child(chip);
    // Above the shell's bars too, because the pointer can be anywhere.
    Some(deferred(layer).with_priority(1).into_any_element())
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use std::rc::Rc;
    use std::sync::Arc;

    use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext, point, size};
    use lapis_model::{Origin, Scene, SongId};
    use lapis_player::queue::Source;
    use lapis_ui::{PageFrame, PageRoom, PageScroll};

    use super::super::{Entry, ListSpec};
    use super::*;
    use crate::made_up;

    struct Page(Entity<SongList>);

    impl gpui::Render for Page {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let list = self.0.read(cx);
            let frame = PageFrame::new("page", &list.scroll).guide(list.guide(cx));
            SongList::above(&self.0, window, cx)
                .into_iter()
                .fold(frame, PageFrame::above)
                .child(self.0.clone())
        }
    }

    #[gpui::test]
    fn rows_only_move_when_dropped_in_the_list(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let songs = lapis_fixtures::picks(SongId(100_000), 5).songs;
        let entries: Arc<[Entry]> = (songs.into_iter())
            .map(|song| Arc::new(song).into())
            .collect();
        let mut spec = ListSpec::new(Source {
            origin: Origin::Other,
            name: "some".into(),
            scene: Scene::Elsewhere,
        });
        spec.on_order = Some(Rc::new(|_, _, _| {}));
        let (page, cx) = cx.add_window_view(|_, cx| {
            Page(cx.new(|cx| SongList::new(entries, spec, PageScroll::new(), cx)))
        });
        let list = page.read_with(cx, |page, _| page.0.clone());
        cx.simulate_resize(size(px(1200.), px(800.)));
        cx.run_until_parked();

        // Drags the first row there and returns the drop position that was
        // shown, and the order after the button was released.
        let drag = |to: Point<Pixels>, cx: &mut VisualTestContext| {
            let first = list.read_with(cx, |list, _| list.scroll.row_bounds(0).unwrap());
            let (left, none) = (MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_down(first.center(), left, none);
            // Passes over the list on its way.
            cx.simulate_mouse_move(first.center() + point(px(0.), px(100.)), left, none);
            cx.simulate_mouse_move(to, left, none);
            let gap = list.read_with(cx, |list, _| list.drag.as_ref().unwrap().gap());
            cx.simulate_mouse_up(to, left, none);
            let order = list.update(cx, |list, cx| {
                let order = std::mem::replace(&mut list.order, (0..5).collect());
                list.arrange(super::super::Moves::Jump, cx);
                order
            });
            cx.run_until_parked();
            (gap, order.to_vec())
        };
        let same = (None, vec![0, 1, 2, 3, 4]);
        let middle = point(px(700.), px(300.));
        assert_eq!(drag(point(px(100.), middle.y), cx), same, "sidebar");
        assert_eq!(
            drag(point(px(-50.), middle.y), cx),
            same,
            "left of the window"
        );
        assert_eq!(
            drag(point(px(1250.), middle.y), cx),
            same,
            "right of the window"
        );
        assert_eq!(drag(point(middle.x, px(770.)), cx), same, "player bar");
        assert_eq!(
            drag(point(middle.x, px(850.)), cx),
            same,
            "below the window"
        );
        let last = (Some(5), vec![1, 2, 3, 4, 0]);
        assert_eq!(
            drag(point(middle.x, px(700.)), cx),
            last,
            "below the last row"
        );
        assert_eq!(drag(point(px(1100.), px(700.)), cx), last);

        // In a narrow window, the side panel covers part of the rows.
        page.update(cx, |_, cx| {
            PageRoom::update(cx, |room| room.covered = px(300.));
        });
        assert_eq!(drag(point(px(1100.), px(700.)), cx), same, "side panel");
    }
}
