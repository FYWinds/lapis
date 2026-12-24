//! The tile with the listening time of the last seven days.

use std::{sync::Arc, time::Duration};

use gpui::{App, FontWeight, Window, div, prelude::*, px, relative};
use lapis_model::{Origin, Scene, Song};
use lapis_player::queue::Source;
use lapis_ui::{ActiveTheme, IconName, SongRow, format::length, tipped};

use super::super::places::Size;
use super::parts::{Head, Shape, inside, pending, quiet, rows, sub};
use super::{Drawn, Frame, drawn};
use crate::data::days;
use crate::pages::home::data::DAYS;
use crate::services::services;
use crate::shell::route::Route;
use crate::text::home_today as text;
use crate::things::song_rows::Group;

pub(super) fn week(frame: &Frame, window: &mut Window, cx: &mut App) -> Drawn {
    let head = Head::new(text::week(), Some(Route::Recent));
    let data = frame.data.read(cx);
    let Some(past) = &data.past else {
        return pending(Shape::Rows, frame);
    };
    let (before, now) = past.days.split_at(DAYS - 7);
    let (sum, sum_before): (Duration, Duration) = (now.iter().sum(), before.iter().sum());
    if sum < Duration::from_secs(60) {
        let text = text::week_none();
        return drawn(quiet(head, IconName::Chart, text, None, frame, cx), None);
    }
    let most = now.iter().max().copied().unwrap_or_default();
    let (now, top): (Vec<Duration>, Vec<_>) = (now.to_vec(), past.top.clone());
    let theme = cx.theme();
    let minutes = sum.as_secs() / 60;
    let number = |number: u64| {
        div()
            .text_size(px(22.))
            .line_height(relative(1.15))
            .font_weight(FontWeight::BOLD)
            .text_color(theme.text)
            .child(number.to_string())
    };
    let total = div()
        .flex()
        .items_end()
        .gap(px(3.))
        .whitespace_nowrap()
        .text_size(theme.text_small)
        .text_color(theme.text_secondary)
        .when(minutes >= 60, |total| {
            total.child(number(minutes / 60)).child(text::week_hours())
        })
        .when(minutes % 60 > 0 || minutes < 60, |total| {
            total
                .child(number(minutes % 60))
                .child(text::week_minutes())
        });
    let change = {
        let by = sum.abs_diff(sum_before);
        if by < Duration::from_secs(60) {
            text::week_same().to_owned()
        } else if sum > sum_before {
            text::week_more(length(by))
        } else {
            text::week_less(length(by))
        }
    };
    let today = days::now().date().weekday().to_monday_zero_offset() as usize;
    let is_small = frame.size == Size::Small;
    // The height available for the bars.
    let room = match frame.size {
        Size::Small => frame.h - 94.,
        Size::Wide => frame.h - 70.,
        Size::Large => 40.,
    };
    let bars = now.iter().enumerate().map(|(at, time)| {
        let is_today = at == 6;
        let day = days::WEEKDAYS[(today + 1 + at) % 7]();
        let tip = if is_today {
            text::week_today(length(*time))
        } else {
            text::week_day(day, length(*time))
        };
        let part = time.as_secs_f32() / most.as_secs_f32().max(1.);
        let (ink, over) = if is_today {
            (theme.ink(0.62), theme.ink(0.62))
        } else {
            (theme.ink(0.16), theme.ink(0.3))
        };
        let bar = div()
            .w_full()
            .max_w(px(26.))
            .h(px((room * part).max(3.)))
            .rounded(px(3.))
            .bg(ink)
            .group_hover("bar", move |style| style.bg(over));
        let label = (!is_small).then(|| {
            div()
                .flex_none()
                .text_size(px(10.))
                .line_height(relative(1.2))
                .text_color(theme.text_tertiary)
                .child(if is_today {
                    text::week_today_short()
                } else {
                    day
                })
        });
        let column = div()
            .group("bar")
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.))
            .child(
                div()
                    .h(px(room))
                    .w_full()
                    .flex()
                    .items_end()
                    .justify_center()
                    .child(bar),
            )
            .children(label);
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(tipped(("bar", at), tip, column))
    });
    let bars = div()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .flex()
        .gap(px(if is_small { 5. } else { 6. }))
        .children(bars.collect::<Vec<_>>());
    let body = match frame.size {
        Size::Small => inside()
            .child(head.draw(frame, cx))
            .child(total)
            .child(bars.mt(px(8.))),
        Size::Wide => inside().child(head.draw(frame, cx)).child(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .items_center()
                .gap(px(18.))
                .child(
                    div()
                        .flex_none()
                        .child(total)
                        .child(sub(cx).whitespace_nowrap().child(change)),
                )
                .child(div().flex_1().min_w_0().h_full().flex().child(bars)),
        ),
        Size::Large => {
            let songs = top.iter().filter_map(|it| {
                let song = services(cx).songs.read(cx).song(it.song)?.clone();
                Some((song, it.times))
            });
            let (songs, times): (Vec<Arc<Song>>, Vec<u32>) = songs.unzip();
            let source = Source {
                origin: Origin::Other,
                name: text::week_most().into(),
                scene: Scene::Elsewhere,
            };
            let upper = div()
                .flex_none()
                .h(px(104.))
                .mb(px(8.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(div().child(total).child(sub(cx).child(change)))
                .child(bars);
            let group = Group::new(songs, source);
            let playing = group.playing(cx);
            let head = head.playing(playing).draw(frame, cx);
            let edit = |at: usize, row: SongRow| row.end(text::times(times[at]));
            let rows =
                (!group.picks.is_empty()).then(|| rows(&group, frame, 112., edit, window, cx));
            let body = inside().child(head).child(upper).children(rows);
            return drawn(body, playing);
        }
    };
    drawn(body, None)
}
