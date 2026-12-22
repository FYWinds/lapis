//! Private roaming as the pages see it: the home pages and its own.

use gpui::{App, Entity, prelude::*};
use lapis_model::{DislikeAbout, DislikeReason, SongId, Track};
use lapis_player::queue::Roam;
use lapis_ui::{IconName, Menu, MenuItem, Toast, toast};

use crate::account;
use crate::asked::Asked;
use crate::playback::Playback;
use crate::services::services;

/// How many of the liked songs stand for all of them.
const LIKE: usize = 3;

pub fn is_on(playback: &Playback) -> bool {
    playback.snapshot().queue.is_roaming()
}

pub fn roam(playback: &Playback) -> &Roam {
    playback.snapshot().queue.roam()
}

/// The song it stands at, whether or not it is what plays.
pub fn song(cx: &App) -> Option<SongId> {
    match roam(services(cx).playback.read(cx)).current()?.track {
        Track::Song(id) => Some(id),
        Track::Episode(_) | Track::File(_) => None,
    }
}

/// Gets the first song, so that one can see it before it plays.
pub fn prepare(cx: &mut App) {
    if !account::is_signed_in(cx) {
        return;
    }
    let like = roam(services(cx).playback.read(cx)).like().to_vec();
    services(cx).engine.player().prepare_roam(like);
}

/// Finds out about the song it stands at.
pub fn know(cx: &mut App) {
    if let Some(song) = song(cx)
        && services(cx).songs.read(cx).song(song).is_none()
    {
        let songs = services(cx).songs.clone();
        songs.update(cx, |songs, cx| songs.want(std::iter::once(song), cx));
    }
}

/// Begins, or goes on where it was left. What plays from it is paused.
pub fn toggle(cx: &mut App) {
    let playback = services(cx).playback.read(cx);
    if is_on(playback) {
        return playback.toggle(cx);
    }
    let like = roam(playback).like().to_vec();
    services(cx).engine.player().start_roam(like);
}

/// Whether the songs are to be like those the account likes.
pub fn is_familiar(cx: &App) -> bool {
    !roam(services(cx).playback.read(cx)).like().is_empty()
}

/// From the next song on they are like the liked ones, or like anything. This
/// one stays.
pub fn set_familiar(familiar: bool, cx: &mut App) {
    let like = if familiar {
        let mut liked: Vec<SongId> = services(cx).library.read(cx).liked().collect();
        fastrand::shuffle(&mut liked);
        liked.truncate(LIKE);
        if liked.is_empty() {
            return toast(cx, Toast::new("还没有喜欢的歌"));
        }
        liked
    } else {
        Vec::new()
    };
    let is_on = is_on(services(cx).playback.read(cx));
    let player = services(cx).engine.player();
    if is_on {
        player.start_roam(like);
    } else {
        player.prepare_roam(like);
    }
}

/// What a dislike of the song that plays can be about. They are asked for when
/// the menu opens, for a menu cannot wait.
pub fn dislike_reasons<V: 'static>(
    song: SongId,
    cx: &mut Context<V>,
) -> Entity<Asked<Vec<DislikeReason>>> {
    cx.new(|cx| Asked::fleeting(move |service| service.dislike_reasons(song), cx))
}

/// The menu that asks for the reason.
pub fn reasons_menu(
    reasons: &Entity<Asked<Vec<DislikeReason>>>,
    choose: impl Fn(DislikeReason, &mut App) + Clone + 'static,
    cx: &App,
) -> Menu {
    let load = reasons.read(cx).load();
    let menu = Menu::new();
    if let Some(list) = load.value() {
        return list.iter().fold(menu, |menu, reason| {
            let (choose, chosen) = (choose.clone(), reason.clone());
            let icon = match reason.about {
                _ if !reason.undoable => IconName::Clock,
                DislikeAbout::Song => IconName::Music,
                DislikeAbout::Artist => IconName::MicVocal,
            };
            menu.item(
                MenuItem::new(reason.label.clone())
                    .icon(icon)
                    .on_select(move |_, cx| choose(chosen.clone(), cx)),
            )
        });
    }
    if load.error().is_some() {
        let reasons = reasons.clone();
        return menu
            .item(MenuItem::new("没能加载出来").disabled(true))
            .item(
                MenuItem::new("重试")
                    .icon(IconName::RotateCw)
                    .stays()
                    .on_select(move |_, cx| {
                        reasons.update(cx, |reasons, cx| reasons.again(cx));
                    }),
            );
    }
    menu.item(MenuItem::new("正在加载…").disabled(true))
}

/// Tells the service, goes on to the next one, and lets the user take it back.
pub fn dislike(reason: DislikeReason, cx: &mut App) {
    let (is_undoable, about) = (reason.undoable, reason.about);
    if !services(cx).engine.player().dislike(reason) {
        return;
    }
    let said = match about {
        _ if !is_undoable => "最近不再放这首歌",
        DislikeAbout::Song => "不会再放这首歌",
        DislikeAbout::Artist => "不会再放这位歌手的歌",
    };
    let said = Toast::new(said).icon(IconName::ThumbsDown);
    toast(
        cx,
        if is_undoable {
            said.action("撤销", |_, cx| {
                services(cx).engine.player().undo_dislike()
            })
        } else {
            said
        },
    );
}
