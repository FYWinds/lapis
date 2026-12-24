//! The text about the item in front, and the list of tracks below it.

use std::time::Duration;

use gpui::{
    AnyElement, App, Context, Div, FontWeight, SharedString, Window, div, hsla, prelude::*, px,
    relative,
};
use lapis_model::Track;
use lapis_ui::{
    ActiveTheme, Badge, Button, ButtonVariant, ContextMenu, DropdownMenu, Ground, Grounded, Icon,
    IconButton, IconName, Levels, Menu, Moved, Skeleton, at_most, metrics, motion, text_width,
    tipped,
};

use super::super::item::{Body, End, Item, Line, Play, Slot};
use super::Covers;
use super::sizes::Sizes;
use crate::data::arrangement;
use crate::data::scripts;
use crate::playing::roaming;
use crate::services::services;
use crate::shell::account;
use crate::shell::navigator;
use crate::text::{common, home_items as text};
use crate::things;
use crate::things::song_marks;

/// Duration of the transition to another song while roaming.
const SWAP: Duration = Duration::from_millis(420);

impl Covers {
    /// Draws the text of one item. `opacity` and `aside` are the current state
    /// of its transition.
    pub(super) fn words(
        &self,
        at: usize,
        (opacity, aside): (f32, f32),
        sizes: &Sizes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let item = &self.items[at];
        let letters: usize = (item.title.text().chars())
            .map(|c| if c > '\u{ff}' { 2 } else { 1 })
            .sum();
        let (part, line) = match letters {
            ..=17 => (1., 1.22),
            18..=34 => (0.82, 1.22),
            _ => (0.6, 1.3),
        };
        let size = px(sizes.title * part);
        let wide = text_width(item.title.clone(), size, FontWeight::BOLD, window, cx);
        let lines = if wide.as_f32() <= sizes.text { 1. } else { 2. };
        let line = (size.as_f32() * line).round();
        let has_about = item.now().is_none();
        let used = sizes.drop
            + 17.
            + 10.
            + line * lines
            + if has_about { 18. } else { 0. }
            + sizes.above_acts
            + 32.;
        let playing = item.playing(cx);
        let label = match playing {
            Some(true) => common::pause(),
            Some(false) if item.now().is_none() => text::resume(),
            _ => item.label,
        };
        let icon = if playing == Some(true) {
            IconName::PauseFilled
        } else {
            IconName::PlayFilled
        };
        let toggled = item.clone();
        let route = item.route;
        let ground = cx.theme().ink(0.09);
        let play = Button::new("play", label)
            .icon(icon)
            .variant(ButtonVariant::Primary)
            .on_click(move |_, _, cx| toggled.toggle(cx));
        let open = div().rounded(px(8.)).bg(ground).child(
            Button::new("open", item.more.clone()).on_click(move |_, _, cx| {
                navigator::go(route, cx);
            }),
        );
        let keep = item.thing.as_ref().filter(|_| item.slot != Slot::Chart);
        let keep = keep.and_then(|thing| {
            let kept = things::is_kept(thing, cx)?;
            let (act, label) = things::keep_words(thing, kept);
            let thing = thing.clone();
            let icon = if kept {
                IconName::Check
            } else {
                IconName::Plus
            };
            Some(
                IconButton::new("keep", icon)
                    .tooltip(label)
                    .locked(account::locked(act, cx))
                    .on_click(move |_, _, cx| things::keep(&thing, !kept, cx)),
            )
        });
        let about = item.clone();
        let more = DropdownMenu::new(
            "more",
            IconButton::new("more-button", IconName::Ellipsis).tooltip(common::more()),
            move |_, cx| menu(&about, cx),
        );
        let theme = cx.theme();
        let (small, second) = (theme.text_small, secondary(cx));
        let head = div()
            .flex_none()
            .h(px(17.))
            .line_height(px(17.))
            .text_size(small)
            .font_weight(FontWeight::MEDIUM)
            .text_color(second)
            .truncate()
            .child(item.kind.clone());
        let title = div()
            .id("title")
            .flex_none()
            .mt(px(4.))
            .mb(px(6.))
            .text_size(size)
            .line_height(px(line))
            .font_weight(FontWeight::BOLD)
            .map(|title| at_most(lines as usize, title))
            .child(item.title.clone());
        let title = match lines as usize {
            // Wrapping leaves some space at the end of a line, so two lines
            // hold less than twice the width.
            2 if wide.as_f32() > sizes.text * 1.9 => {
                tipped("title-tip", item.title.clone(), title).into_any_element()
            }
            _ => title.into_any_element(),
        };
        let about = has_about.then(|| {
            div()
                .flex_none()
                .h(px(18.))
                .line_height(px(18.))
                .text_color(second)
                .truncate()
                .child(item.about.clone())
        });
        let acts = div()
            .flex_none()
            .mt(px(sizes.above_acts))
            .h(px(32.))
            .flex()
            .items_center()
            .gap(px(if sizes.narrow { 4. } else { 8. }))
            .child(play)
            .child(open)
            .children(keep)
            .child(more);
        let rest = match item.now() {
            Some(song) => self.now(item, song, sizes, window, cx),
            None => {
                let room = sizes.words() - used - sizes.above_list;
                let rows = (room / sizes.row).floor().max(0.) as usize;
                let rows: Vec<_> = if matches!(item.body, Body::Waits) {
                    waiting_rows(rows, sizes)
                        .map(|row| row.px(px(8.)).into_any_element())
                        .collect()
                } else {
                    (0..rows.min(item.lines().len()))
                        .map(|at| row(item, at, sizes, cx))
                        .collect()
                };
                div()
                    .mt(px(sizes.above_list))
                    .mx(px(-8.))
                    .flex()
                    .flex_col()
                    .children(rows)
                    .into_any_element()
            }
        };
        div()
            .id(("words", at))
            .absolute()
            .left(px(metrics::GUTTER + aside))
            .top(px(sizes.head()))
            .w(px(sizes.text))
            .h(px(sizes.words()))
            .pt(px(sizes.drop))
            .flex()
            .flex_col()
            .opacity(opacity)
            .child(head)
            .child(title)
            .children(about)
            .child(acts)
            .child(rest)
            .into_any_element()
    }

    /// The current song of roaming.
    fn now(
        &self,
        item: &Item,
        song: &lapis_model::Song,
        sizes: &Sizes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let come = (self.swapped.as_ref()).map_or(1., |swapped| {
            motion::since(swapped.since, SWAP, motion::EMPHASIZED_OUT, window, cx)
        });
        let names = scripts::song(song, cx);
        // Artists and album share a line, so both use the same script.
        let script = names.artists.of_beside([&*song.album.name]);
        let by = song_marks::artists(song, cx).script(script).text(" · ");
        let by = song_marks::album(by, &song.album);
        let is_on = item.playing(cx).is_some();
        let buttons = self.reasons.as_ref().filter(|_| is_on).map(|(_, reasons)| {
            let (reasons, now) = (reasons.clone(), services(cx).playback.read(cx));
            let waits = roaming::roam(now).is_waiting();
            div()
                .mt(px(if sizes.row < 36. { 2. } else { 8. }))
                .ml(px(-8.))
                .flex()
                .gap(px(4.))
                .child(DropdownMenu::new(
                    "dislike",
                    IconButton::new("dislike-button", IconName::ThumbsDown)
                        .tooltip(common::dislike()),
                    move |_, cx| roaming::reasons_menu(&reasons, roaming::dislike, cx),
                ))
                .child(
                    IconButton::new("next", IconName::SkipForwardFilled)
                        .tooltip(common::next())
                        .disabled(waits)
                        .on_click(|_, _, cx| services(cx).engine.player().next()),
                )
        });
        let theme = cx.theme();
        div()
            .relative()
            .top(px(6. * (1. - come)))
            .opacity(come)
            .mt(px(if sizes.row < 36. { 16. } else { 28. }))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .text_size(theme.text_small)
                    .text_color(tertiary(cx))
                    .child(item.about.clone()),
            )
            .child(
                div()
                    .text_size(theme.text_title)
                    .line_height(relative(1.35))
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_clamp(2)
                    .text_ellipsis()
                    .child(song_marks::title(song, cx)),
            )
            .child(div().truncate().text_color(secondary(cx)).child(by))
            .children(buttons)
            .into_any_element()
    }
}

/// Text on the colors of a cover needs more contrast than on a plain page.
pub(super) fn secondary(cx: &App) -> gpui::Hsla {
    let dark = hsla(240. / 360., 0.08, 0.82, 1.);
    lapis_ui::on_dark_or_light(dark, hsla(240. / 360., 0.08, 0.28, 1.), cx)
}

pub(super) fn tertiary(cx: &App) -> gpui::Hsla {
    let dark = hsla(240. / 360., 0.08, 0.72, 1.);
    lapis_ui::on_dark_or_light(dark, hsla(240. / 360., 0.06, 0.38, 1.), cx)
}

/// Placeholder rows for the tracks.
pub(super) fn waiting_rows(count: usize, sizes: &Sizes) -> impl Iterator<Item = Div> {
    let row = sizes.row;
    let bar = |width: f32| Skeleton::bar(px(width), px(9.));
    let widths = [120., 84., 150., 96., 132., 70., 110., 90.];
    widths.into_iter().cycle().take(count).map(move |width| {
        div()
            .h(px(row))
            .flex()
            .items_center()
            .gap(px(16.))
            .child(bar(12.))
            .child(bar(width))
    })
}

/// A numbered row without a cover, like the track list on a record sleeve.
fn row(item: &Item, at: usize, sizes: &Sizes, cx: &App) -> AnyElement {
    let Line {
        track,
        title,
        by,
        end,
        blocked,
    } = item.lines()[at].clone();
    let theme = cx.theme();
    let playback = services(cx).playback.read(cx);
    let playing = (playback.track() == Some(track)).then(|| playback.is_playing());
    let (hover, quiet) = (theme.ink(0.08), tertiary(cx));
    let is_episode = matches!(track, Track::Episode(_));
    let icon = if playing == Some(true) {
        IconName::PauseFilled
    } else {
        IconName::PlayFilled
    };
    let number = match playing {
        Some(moving) => Levels::new(px(12.), theme.accent, moving).into_any_element(),
        None if is_episode => Icon::new(IconName::PlayFilled)
            .size(px(10.))
            .color(quiet)
            .into_any_element(),
        None => SharedString::from((at + 1).to_string()).into_any_element(),
    };
    let (pressed, twice) = (item.clone(), item.clone());
    let first = div()
        .id("number")
        .relative()
        .flex_none()
        .w(px(20.))
        .h(px(28.))
        .text_size(theme.text_small)
        .text_color(quiet)
        .font_features(lapis_ui::format::tabular())
        .cursor_pointer()
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            pressed.press(at, cx);
        })
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .group_hover("line", |style| style.invisible())
                .child(number),
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .invisible()
                .group_hover("line", |style| style.visible())
                .child(Icon::new(icon).size(px(14.)).color(theme.text)),
        );
    let ink = match (&blocked, playing) {
        (Some(_), _) => quiet,
        (_, Some(_)) => theme.accent,
        _ => theme.text,
    };
    let mark = blocked.map(|(word, why)| tipped("why", why, Badge::new(word)));
    let end = match end {
        End::Text(text) => div()
            .text_size(theme.text_small)
            .text_color(quiet)
            .font_features(lapis_ui::format::tabular())
            .child(text)
            .into_any_element(),
        End::Moved(moved) => div().children(moved.map(Moved)).into_any_element(),
    };
    let line = div()
        .id(("line", at))
        .h(px(sizes.row))
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(8.))
        .ground(Ground::new(theme.radius_md).group("line").hover(hover))
        .on_click(move |event, _, cx| {
            if event.click_count() == 2 {
                twice.press(at, cx);
            }
        })
        .child(first)
        .child(
            div()
                .min_w(px(40.))
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .text_color(ink)
                .child(title),
        )
        .children(mark)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(theme.text_small)
                .text_color(quiet)
                .child(by),
        )
        .child(div().flex_none().child(end));
    match (&item.play, track) {
        (Play::Group(group), _) => {
            let group = group.clone();
            ContextMenu::new(("line-menu", at), line, move |_, cx| group.menu(at, cx))
                .into_any_element()
        }
        (Play::Episodes(group), _) => {
            let group = group.clone();
            ContextMenu::new(("line-menu", at), line, move |_, cx| group.menu(at + 1, cx))
                .into_any_element()
        }
        (Play::Thing(thing), Track::Song(id)) => {
            let thing = thing.clone();
            ContextMenu::new(("line-menu", at), line, move |_, cx| {
                things::song_menu(&thing, id, cx)
            })
            .into_any_element()
        }
        _ => line.into_any_element(),
    }
}

pub(super) fn menu(item: &Item, cx: &App) -> Menu {
    if let Some(thing) = &item.thing {
        return things::menu(thing, cx);
    }
    let toggled = item.clone();
    let play = lapis_ui::MenuItem::new(item.label)
        .icon(IconName::Play)
        .on_select(move |_, cx| toggled.toggle(cx));
    let pin = match item.slot {
        Slot::Roam => lapis_store::Pin::Roam,
        _ => lapis_store::Pin::Local,
    };
    let name = if item.slot == Slot::Roam {
        common::roaming()
    } else {
        common::local_and_downloads()
    };
    Menu::new()
        .item(play)
        .separator()
        .item(arrangement::pin_item(pin, name.into(), cx))
}
