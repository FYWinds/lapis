//! The Roam tile.

use std::rc::Rc;

use gpui::{AnyElement, App, Window, div, prelude::*, px};
use lapis_ui::{ActiveTheme, Cover, DropdownMenu, IconButton, IconName};

use super::super::places::Size;
use super::parts::{
    Head, Shape, Small, Wide, about, failed, inside, name, over_button, pending, play_button,
};
use super::{Drawn, Frame, drawn};
use crate::data::artwork;
use crate::pages::home::item::Play;
use crate::playing::roaming;
use crate::services::services;
use crate::shell::route::Route;
use crate::text::{common, home_today as text};
use crate::things::song_actions;
use crate::things::song_marks;

fn tool(id: &'static str, icon: IconName, tip: &'static str, frame: &Frame) -> IconButton {
    let (side, sign) = match frame.size {
        Size::Large => (36., 17.),
        Size::Wide => (30., 17.),
        Size::Small => (28., 15.),
    };
    IconButton::new(id, icon)
        .size(px(side))
        .icon_size(px(sign))
        .tooltip(tip)
}

pub(super) fn roam(frame: &Frame, window: &mut Window, cx: &mut App) -> Drawn {
    let to = Some(Route::Roam);
    let song = roaming::song(cx).and_then(|id| services(cx).songs.read(cx).shown(id));
    let Some(song) = song else {
        if roaming::failure(cx).is_some() {
            let head = Head::new(common::roaming(), to);
            return failed(head, Rc::new(roaming::prepare), frame, cx);
        }
        return pending(Shape::One, frame);
    };
    let playback = services(cx).playback.read(cx);
    let playing = roaming::is_on(playback).then(|| playback.is_playing());
    let waits = roaming::roam(playback).is_waiting();
    let is_on = playing.is_some();
    let id = song.id;
    let liked = services(cx).library.read(cx).is_liked(id);
    let accent = cx.theme().accent;
    let (heart, tip) = if liked {
        (IconName::HeartFilled, common::unlike())
    } else {
        (IconName::Heart, common::like())
    };
    let like = tool("tile-like", heart, tip, frame)
        .when(liked, |button| button.color(accent))
        .on_click(move |_, _, cx| song_actions::like(id, !liked, cx));
    let today = frame.today.clone();
    let no = DropdownMenu::new(
        "tile-dislike",
        tool(
            "dislike-button",
            IconName::ThumbsDown,
            common::dislike(),
            frame,
        )
        .disabled(waits),
        move |_, cx| match today.update(cx, |today, cx| today.reasons(id, cx)) {
            Ok(reasons) => roaming::reasons_menu(&reasons, roaming::dislike, cx),
            Err(_) => lapis_ui::Menu::new(),
        },
    );
    let skip = tool(
        "tile-skip",
        IconName::SkipForwardFilled,
        text::skip(),
        frame,
    )
    .disabled(waits)
    .on_click(|_, _, cx| services(cx).engine.player().next());
    // Only the play button is visible until Roam starts, but the others keep
    // their space.
    let when_on = |button: AnyElement| div().when(!is_on, |it| it.invisible()).child(button);
    let artwork = (song.album.artwork.clone(), artwork::seed(&song.album));
    let play = Play::Roam;
    let body = match frame.size {
        Size::Large => {
            let head = Head::new(common::roaming(), to).playing(playing);
            let ratio = frame.w / frame.h;
            let is_low = ratio >= 1.2;
            let side = if is_low {
                (frame.h - 66.).min(frame.w - 172.)
            } else {
                (frame.h - 112.).min(frame.w - 76.)
            };
            let side = side.max(60.).floor();
            let (artwork, seed) = &artwork;
            let cover = artwork::cover(artwork, *seed, px(side), window, cx);
            let picture = div()
                .relative()
                .flex_none()
                .child(Cover::new(cover, px(side)).radius(cx.theme().radius_md))
                .child(over_button(&play, cx));
            let ground = cx.theme().ink(0.05);
            let tools = [
                when_on(like.into_any_element()),
                when_on(no.into_any_element()),
                when_on(skip.into_any_element()),
            ];
            let tools = tools.map(|button| button.rounded_full().bg(ground));
            let words = div()
                .min_w_0()
                .child(name(song_marks::title(&song, cx), None, is_on, cx))
                .child(about(&song, cx));
            let head = head.draw(frame, cx);
            if is_low {
                let beside = div()
                    .flex_1()
                    .min_w_0()
                    .h(px(side))
                    .flex()
                    .flex_col()
                    .justify_end()
                    .child(words)
                    .child(
                        div()
                            .mt(px(14.))
                            .mb(px(22.))
                            .flex()
                            .gap(px(6.))
                            .children(tools),
                    );
                inside().child(head).child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .items_center()
                        .gap(px(16.))
                        .child(picture)
                        .child(beside),
                )
            } else {
                let is_high = ratio <= 0.6;
                let column = div().flex().flex_col().gap(px(6.)).children(tools);
                let upper = div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .when(!is_high, |upper| upper.flex_1().min_h_0())
                    .child(picture)
                    .child(column);
                let body = div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap(px(if is_high { 16. } else { 10. }))
                    .when(is_high, |body| body.justify_center().pb(px(28.)))
                    .child(upper)
                    .child(words);
                inside().child(head).child(body)
            }
            .into_any_element()
        }
        Size::Wide => {
            let foot = div()
                .ml(px(-7.))
                .flex()
                .gap(px(4.))
                .child(when_on(no.into_any_element()))
                .child(when_on(like.into_any_element()))
                .child(when_on(skip.into_any_element()));
            Wide {
                about: about(&song, cx).into_any_element(),
                foot: Some(foot.into_any_element()),
                play: Some(play),
                ..Wide::new(
                    artwork,
                    Head::new(common::roaming(), to),
                    song_marks::title(&song, cx),
                )
            }
            .draw(frame, window, cx)
        }
        Size::Small => Small {
            artwork,
            open: None,
            name: common::roaming().into(),
            to,
            about: song_marks::title(&song, cx),
            lit: is_on,
            buttons: vec![
                when_on(skip.into_any_element()).into_any_element(),
                play_button(&play, cx).into_any_element(),
            ],
        }
        .draw(frame, window, cx),
    };
    drawn(body, playing)
}
