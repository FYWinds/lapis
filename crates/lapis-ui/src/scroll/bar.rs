//! The bar along the right edge, the bubble beside it and the marks along it.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, DispatchPhase, EntityId, FontWeight, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, SharedString, Task, Window, canvas, div,
    linear_color_stop, linear_gradient, prelude::*, px,
};
use gpui_base::transition;

use super::{BOTTOM, PageScroll, Place, RowSpan};
use crate::metrics::{TOP_BAR, centering};
use crate::{ActiveTheme, Glass, PageRoom, format, motion};

/// Rows from which a list has the bubble.
const LONG: usize = 400;
const LEAST_THUMB: f32 = 28.;
/// This close to the right edge the pointer brings the scroll bar out.
const NEAR: f32 = 28.;
const BUBBLE: f32 = 34.;
/// Pixels a millisecond from which scrolling counts as travelling.
const FAST: f32 = 4.;
/// How long the bubble stays after that.
const LINGER: Duration = Duration::from_millis(700);
/// How long the thumb takes back to the page after a drag.
const LEAD_BACK: Duration = Duration::from_millis(300);

#[derive(Debug, Clone, Copy)]
pub(super) struct Drag {
    /// From the thumb's middle to where the pointer took hold of it.
    grip: f32,
    /// Where on the bar the thumb is, from 0 to 1.
    at: f32,
    row: Option<usize>,
}

#[derive(Default)]
pub(super) struct Bar {
    near: bool,
    pub drag: Option<Drag>,
    /// After a drag the thumb goes from here to where the page really is.
    settle: Option<(f32, Instant)>,
    /// The bubble shows until then.
    travelling: Option<Instant>,
    /// Where the bubble is, while it shows.
    bubble: Option<Bounds<Pixels>>,
    /// Offset and time of the last frame.
    last: Option<(f32, Instant)>,
    /// Draws once more when that is over.
    wake: Option<(Instant, Task<()>)>,
}

/// The bar and its thumb, in pixels from the bar's top.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Track {
    length: f32,
    thumb: f32,
}

impl Track {
    fn new(page: f32, most: f32) -> Self {
        let length = (page - TOP_BAR - BOTTOM).max(LEAST_THUMB);
        let thumb = (length * page / (page + most)).clamp(LEAST_THUMB, length);
        Self { length, thumb }
    }

    /// The thumb's top with the page `at` between its top (0) and its end (1).
    fn top(self, at: f32) -> f32 {
        (self.length - self.thumb) * at
    }

    fn middle(self, at: f32) -> f32 {
        self.top(at) + self.thumb / 2.
    }

    /// Where the page is with the thumb's middle there.
    fn at(self, middle: f32) -> f32 {
        let room = self.length - self.thumb;
        if room <= 0. {
            return 0.;
        }
        ((middle - self.thumb / 2.) / room).clamp(0., 1.)
    }
}

/// The last place that begins at or before `row`.
fn place_at(places: &[Place], row: usize) -> Option<&Place> {
    places[..places.partition_point(|place| place.row <= row)].last()
}

/// Where a drag to `at` takes the page, and the row the bubble names. The
/// thumb stays with the pointer; the page stops where places begin.
fn drag_target(
    at: f32,
    most: f32,
    span: Option<RowSpan>,
    places: &[Place],
) -> (f32, Option<usize>) {
    let offset = at * most;
    let Some(span) = span else {
        return (offset, None);
    };
    let row = span.row_at(at);
    match place_at(places, row) {
        // Above the list there is only the page's header, and the end is the end.
        Some(place) if offset >= span.offset_of(0) && at < 0.9995 => {
            (span.offset_of(place.row).min(most), Some(place.row))
        }
        _ => (offset, Some(row)),
    }
}

/// Where each group begins along the bar, leaving out those too close to the
/// one before.
fn group_marks(places: &[Place], span: RowSpan, track: Track) -> Vec<(f32, SharedString)> {
    let mut marks: Vec<(f32, SharedString)> = Vec::new();
    let mut group = &SharedString::default();
    for place in places {
        if place.group == *group {
            continue;
        }
        group = &place.group;
        let y = track.middle(span.at_row(place.row));
        if marks.last().is_none_or(|(last, _)| y - last >= 24.) && !group.is_empty() {
            marks.push((y, group.clone()));
        }
    }
    marks
}

/// What the frame's handlers share.
#[derive(Clone)]
pub(super) struct Grip {
    pub scroll: PageScroll,
    pub places: Rc<[Place]>,
    pub view: EntityId,
}

impl Grip {
    fn span(&self) -> Option<RowSpan> {
        self.scroll.0.rows.get().filter(|span| span.count >= LONG)
    }

    fn track(&self) -> Track {
        Track::new(self.scroll.page_height(), self.scroll.most())
    }

    /// The pointer along the bar.
    fn along(&self, y: Pixels) -> f32 {
        (y - self.scroll.0.handle.bounds().top()).as_f32() - TOP_BAR
    }

    fn begin(&self, event: &MouseDownEvent, on_bar: bool, cx: &mut App) {
        let track = self.track();
        let most = self.scroll.most();
        let at = self.scroll.offset().as_f32() / most.max(1.);
        let grip = self.along(event.position.y) - track.middle(at);
        self.scroll.0.glide.set(None);
        self.scroll.0.bar.borrow_mut().drag = Some(Drag {
            // On the empty bar the thumb comes to the pointer.
            grip: if on_bar && grip.abs() > track.thumb / 2. {
                0.
            } else {
                grip
            },
            at,
            row: None,
        });
        self.drag_to(event.position.y, cx);
    }

    fn drag_to(&self, y: Pixels, cx: &mut App) {
        let along = self.along(y);
        let (track, most) = (self.track(), self.scroll.most());
        let target = {
            let mut bar = self.scroll.0.bar.borrow_mut();
            let Some(drag) = &mut bar.drag else {
                return;
            };
            drag.at = track.at(along - drag.grip);
            let (offset, row) = drag_target(drag.at, most, self.span(), &self.places);
            drag.row = row;
            offset
        };
        self.scroll.set(target);
        cx.notify(self.view);
    }

    fn end(&self, cx: &mut App) {
        let mut bar = self.scroll.0.bar.borrow_mut();
        if let Some(drag) = bar.drag.take() {
            bar.settle = Some((drag.at, Instant::now()));
            bar.travelling = Some(Instant::now() + LINGER);
            cx.notify(self.view);
        }
    }

    fn set_near(&self, near: bool, cx: &mut App) {
        let mut bar = self.scroll.0.bar.borrow_mut();
        if bar.near != near {
            bar.near = near;
            if !near && bar.bubble.is_some() {
                bar.travelling = Some(Instant::now() + LINGER);
            }
            cx.notify(self.view);
        }
    }
}

/// The scroll bar, the bubble beside it and the marks along it.
pub(super) fn scroll_bar(grip: &Grip, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let scroll = &grip.scroll;
    let (page, most) = (scroll.page_height(), scroll.most());
    if most < 2. {
        return None;
    }
    let now = Instant::now();
    let offset = scroll.offset().as_f32();
    let track = grip.track();
    let room = PageRoom::get(cx);
    let span = grip.span();
    let (near, drag, settle, travelling) = {
        let mut bar = scroll.0.bar.borrow_mut();
        if let Some((last, at)) = bar.last {
            let passed = (now - at).as_secs_f32() * 1000.;
            if (offset - last).abs() / passed.max(8.) > FAST {
                bar.travelling = Some(now + LINGER);
            }
        }
        bar.last = Some((offset, now));
        let travelling = bar.travelling.filter(|until| *until > now);
        bar.travelling = travelling;
        match travelling {
            None => bar.wake = None,
            Some(until) if bar.wake.as_ref().is_none_or(|(at, _)| *at != until) => {
                let view = grip.view;
                let task = window.spawn(cx, async move |cx| {
                    cx.background_executor().timer(until - now).await;
                    let _ = cx.update(|_, cx| cx.notify(view));
                });
                bar.wake = Some((until, task));
            }
            Some(_) => {}
        }
        (bar.near, bar.drag, bar.settle, travelling.is_some())
    };

    let real = (offset / most).clamp(0., 1.);
    let at = match (drag, settle) {
        (Some(drag), _) => drag.at,
        (None, Some((from, since))) => {
            let done = motion::since(since, LEAD_BACK, motion::EMPHASIZED_OUT, window, cx);
            if done >= 1. {
                scroll.0.bar.borrow_mut().settle = None;
            }
            from + (real - from) * done
        }
        (None, None) => real,
    };

    let dragging = drag.is_some();
    let lively = near || dragging;
    let color = transition(
        "scroll-thumb",
        if lively { 0.24 } else { 0.14 },
        motion::fade(),
        window,
        cx,
    );
    let shown = transition(
        "scroll-bubble",
        if span.is_some() && room.covered <= px(0.) && (lively || travelling) {
            1.
        } else {
            0.
        },
        motion::fade(),
        window,
        cx,
    );
    if shown <= 0. {
        scroll.0.bar.borrow_mut().bubble = None;
    }
    let bubble = span.filter(|_| shown > 0.).map(|span| {
        let row = drag
            .and_then(|drag| drag.row)
            .unwrap_or_else(|| span.row_at(at));
        let place = place_at(&grip.places, row).map(|place| place.label.clone());
        let (begin, noted) = (grip.clone(), scroll.clone());
        let theme = cx.theme();
        div()
            .id("scroll-bubble")
            .absolute()
            .right(room.right + px(18. - 6. * (1. - shown)))
            .top(px(TOP_BAR + track.middle(at) - BUBBLE / 2.))
            .h(px(BUBBLE))
            .px(px(14.))
            .flex()
            .items_center()
            .gap(px(6.))
            .opacity(shown)
            .map(|bubble| {
                if dragging {
                    bubble.cursor_grabbing()
                } else {
                    bubble.cursor_grab()
                }
            })
            .block_mouse_except_scroll()
            .text_size(theme.text_small)
            .text_color(theme.text_secondary)
            .whitespace_nowrap()
            .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                begin.begin(event, false, cx);
            })
            .child(Glass::small(px(BUBBLE / 2.)).backing(0.35).pane(cx))
            .child(
                canvas(
                    move |bounds, _, _| noted.0.bar.borrow_mut().bubble = Some(bounds),
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
            .child(
                div()
                    .text_size(theme.text_body)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child(format::thousands(row + 1)),
            )
            .child(format!("/ {}", format::thousands(span.count)))
            .children(place.map(|label| {
                div()
                    .ml(px(6.))
                    .pl(px(10.))
                    .border_l_1()
                    .border_color(theme.border_strong)
                    .text_color(theme.text)
                    .child(label)
            }))
    });

    let marked = transition(
        "scroll-marks",
        if dragging { 1. } else { 0. },
        motion::fade(),
        window,
        cx,
    );
    let marks = span
        .filter(|_| marked > 0.)
        .map(|span| group_marks(&grip.places, span, track))
        .filter(|marks| !marks.is_empty())
        .map(|marks| {
            let theme = cx.theme();
            div()
                .absolute()
                .top(px(TOP_BAR + span.map_or(0., |span| span.head)))
                .bottom(px(BOTTOM))
                .right(room.right + px(10.))
                .w(px(54.))
                .opacity(marked)
                .bg(linear_gradient(
                    270.,
                    linear_color_stop(theme.window.opacity(0.86), 0.4),
                    linear_color_stop(theme.window.opacity(0.), 1.),
                ))
                .children(marks.into_iter().map(|(y, label)| {
                    let y = (y - span.map_or(0., |span| span.head)).max(10.);
                    div()
                        .absolute()
                        .right(px(6.))
                        .top(px(y - 9.))
                        .text_size(theme.text_caption)
                        .text_color(theme.text_tertiary)
                        .child(label)
                }))
        });

    // Follows the pointer everywhere, also while it is off the bar.
    let watch = {
        let grip = grip.clone();
        canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, window, _| {
                let moving = grip.clone();
                let right = bounds.right() - room.right;
                let band = px(TOP_BAR)..px(TOP_BAR + track.length);
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    if event.pressed_button == Some(MouseButton::Left)
                        && moving.scroll.0.bar.borrow().drag.is_some()
                    {
                        moving.drag_to(event.position.y, cx);
                        return;
                    }
                    let y = event.position.y - bounds.top();
                    let from_edge = right - event.position.x;
                    // The bubble counts as part of the bar once it is out.
                    let bubble = moving.scroll.0.bar.borrow().bubble;
                    let on_bubble = bubble.is_some_and(|it| it.contains(&event.position));
                    let on_bar = from_edge < px(NEAR) && band.contains(&y);
                    let inside = from_edge >= px(0.);
                    moving.set_near(inside && (on_bar || on_bubble), cx);
                });
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        grip.end(cx);
                    }
                });
            },
        )
        .absolute()
        .inset_0()
        .size_full()
    };

    let begin = grip.clone();
    let theme = cx.theme();
    Some(
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(page))
            .child(watch)
            .children(marks)
            .child(
                div()
                    .id("scroll-bar")
                    .absolute()
                    .top(px(TOP_BAR))
                    .bottom(px(BOTTOM))
                    .right(room.right)
                    .w(px(10.))
                    .block_mouse_except_scroll()
                    .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                        begin.begin(event, true, cx);
                    })
                    .child(
                        div()
                            .absolute()
                            .left(centering(px(10.), px(4.), window))
                            .top(px(track.top(at)))
                            .w(px(4.))
                            .h(px(track.thumb))
                            .rounded(px(2.))
                            .bg(theme.ink(color)),
                    ),
            )
            .children(bubble)
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::BAR_ROOM;

    /// Ten thousand rows below a header of 300 pixels in a window 760 high.
    const SPAN: RowSpan = RowSpan {
        left: 0.,
        width: 800.,
        top: 392.,
        head: 32.,
        row: 56.,
        count: 10_000,
    };
    const PAGE: f32 = 760.;

    fn most() -> f32 {
        SPAN.top + SPAN.row * SPAN.count as f32 + BAR_ROOM + 16. - PAGE
    }

    fn months() -> Vec<Place> {
        [
            (0, "2026 年 12 月", "2026"),
            (40, "2026 年 11 月", "2026"),
            (5000, "2025 年 3 月", "2025"),
        ]
        .map(|(row, label, group)| Place {
            row,
            label: label.into(),
            group: group.into(),
        })
        .to_vec()
    }

    #[test]
    fn the_thumb_reaches_both_ends_and_finds_its_way_back() {
        let track = Track::new(PAGE, most());
        assert_eq!(track.thumb, LEAST_THUMB);
        assert_eq!(track.top(0.), 0.);
        assert_eq!(track.top(1.) + track.thumb, track.length);
        for at in [0., 0.25, 1.] {
            assert!((track.at(track.middle(at)) - at).abs() < 1e-4);
        }
        // Beyond its ends the pointer moves nothing.
        assert_eq!((track.at(-50.), track.at(9999.)), (0., 1.));
    }

    #[test]
    fn the_bar_names_the_first_row_at_its_top_and_the_last_at_its_end() {
        assert_eq!(SPAN.row_at(0.), 0);
        assert_eq!(SPAN.row_at(1.), 9_999);
        // What it names in between is on screen.
        for at in [0.1, 0.5, 0.9] {
            let first = (at * most() - SPAN.offset_of(0)) / SPAN.row;
            let named = SPAN.row_at(at) as f32;
            assert!(
                named >= first - 1. && named <= first + PAGE / SPAN.row,
                "{at}"
            );
        }
    }

    #[test]
    fn dragging_stops_where_a_month_begins() {
        let months = months();
        let (offset, row) = drag_target(0.7, most(), Some(SPAN), &months);
        assert_eq!((offset, row), (SPAN.offset_of(5000), Some(5000)));
        // Anywhere in the same month gives the same place.
        assert_eq!(drag_target(0.8, most(), Some(SPAN), &months).0, offset);
    }

    #[test]
    fn dragging_is_free_over_the_header_at_the_end_and_without_places() {
        let months = months();
        let header = 100. / most();
        assert_eq!(
            drag_target(header, most(), Some(SPAN), &months).0,
            header * most()
        );
        assert_eq!(
            drag_target(1., most(), Some(SPAN), &months),
            (most(), Some(9_999))
        );
        assert_eq!(drag_target(0.5, most(), Some(SPAN), &[]).0, 0.5 * most());
        assert_eq!(drag_target(0.5, 800., None, &months), (400., None));
    }

    #[test]
    fn years_are_marked_once_and_never_on_top_of_each_other() {
        let track = Track::new(PAGE, most());
        let marks = group_marks(&months(), SPAN, track);
        let labels: Vec<_> = marks.iter().map(|(_, label)| label.as_ref()).collect();
        assert_eq!(labels, ["2026", "2025"]);

        let crowded: Vec<Place> = (0..100)
            .map(|year| Place {
                row: year * 10,
                label: "".into(),
                group: format!("{}", 2100 - year).into(),
            })
            .collect();
        let marks = group_marks(&crowded, SPAN, track);
        assert!(marks.windows(2).all(|pair| pair[1].0 - pair[0].0 >= 24.));
    }

    #[test]
    fn a_place_covers_the_rows_up_to_the_next_one() {
        let months = months();
        let label = |row| place_at(&months, row).map(|place| place.row);
        assert_eq!(
            (label(0), label(39), label(40), label(9_999)),
            (Some(0), Some(0), Some(40), Some(5000))
        );
        assert_eq!(place_at(&[], 5), None);
    }
}
