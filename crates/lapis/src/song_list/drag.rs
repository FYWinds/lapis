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
    gap: Option<usize>,
}

impl Drag {
    /// The drop position, as the number of rows above it.
    pub fn gap(&self) -> Option<usize> {
        self.gap
    }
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

    fn dragged(&mut self, to: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = &mut self.drag else {
            return;
        };
        drag.at = to;
        if drag.rows.is_empty() {
            let way = to - drag.from;
            if way.x.as_f32().hypot(way.y.as_f32()) < START {
                return;
            }
            drag.rows = if self.picked.contains(&drag.entry) {
                self.picked.clone()
            } else {
                HashSet::from([drag.entry])
            };
            self.picked = drag.rows.clone();
        }
        drag.gap = self.scroll.gap_at(to.y);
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
    if scroll.roll(at.y) {
        // Scrolling changes the drop position even if the pointer is still.
        let list = list.clone();
        window.on_next_frame(move |_, cx| {
            list.update(cx, |list, cx| {
                if let Some(drag) = &mut list.drag {
                    drag.gap = list.scroll.gap_at(drag.at.y);
                    cx.notify();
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
