//! Private roaming as the pages see it: the home pages and its own.

use std::sync::Arc;

use gpui::{App, Context, Entity, Global, prelude::*};
use lapis_model::{Backend, DislikeAbout, DislikeReason, Error, MetIn, SongId, Track};
use lapis_player::queue::Roam;
use lapis_ui::{IconName, Menu, MenuItem, Toast, refresh_menu, toast};

use crate::data::asked::Asked;
use crate::playing::playback::Playback;
use crate::services::services;
use crate::shell::account;
use crate::shell::navigator;
use crate::text::{common, playing as text};

/// How one song came to follow another.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Way {
    On,
    Disliked,
    /// The one before is taken back.
    Back,
}

/// What the player does not tell about its roaming.
#[derive(Default)]
struct About {
    /// What was done to which song.
    way: Option<(SongId, Way)>,
    /// The first song was asked for by a page and not by the user.
    is_quiet: bool,
    failure: Option<Error>,
}

impl Global for About {}

/// How it went on from this song.
pub fn way(from: SongId, cx: &App) -> Way {
    match cx.try_global::<About>().and_then(|about| about.way) {
        Some((song, way)) if song == from => way,
        _ => Way::On,
    }
}

/// Why there is no song to begin with.
pub fn failure(cx: &App) -> Option<Error> {
    cx.try_global::<About>()?.failure.clone()
}

/// There were no songs. Says whether the user is to be told, or a page shows
/// it where the song would be.
pub fn failed(error: Error, cx: &mut App) -> bool {
    let about = cx.default_global::<About>();
    about.failure = Some(error);
    !std::mem::take(&mut about.is_quiet)
}

/// Somebody else is signed in.
pub fn forget(cx: &mut App) {
    cx.set_global(About::default());
}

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
    let before = roam(services(cx).playback.read(cx));
    if before.current().is_some() {
        return;
    }
    let like = before.like().to_vec();
    let about = cx.default_global::<About>();
    (about.is_quiet, about.failure) = (true, None);
    services(cx).engine.player().prepare_roam(like);
}

/// Finds out about the song it stands at.
pub fn know(cx: &mut App) {
    let Some(song) = song(cx) else {
        return;
    };
    let songs = services(cx).songs.clone();
    if songs.read(cx).song(song).is_some() {
        return;
    }
    let along = services(cx).engine.player().picked_song(song);
    songs.update(cx, |songs, cx| match along {
        Some(along) => songs.add(vec![along], cx),
        None => songs.want(std::iter::once(song), cx),
    });
}

/// Begins, or goes on where it was left. What plays from it is paused.
pub fn toggle(cx: &mut App) {
    let playback = services(cx).playback.read(cx);
    if is_on(playback) {
        return playback.toggle(cx);
    }
    let like = roam(playback).like().to_vec();
    cx.default_global::<About>().is_quiet = false;
    services(cx).engine.player().start_roam(like);
}

/// Whether the songs are to be like those the account likes.
pub fn is_familiar(cx: &App) -> bool {
    !roam(services(cx).playback.read(cx)).like().is_empty()
}

/// From the next song on they are like the liked ones, or like anything. This
/// one stays. Without a liked song it says so and nothing changes.
pub fn set_familiar(familiar: bool, cx: &mut App) -> bool {
    let like = if familiar {
        let mut liked: Vec<SongId> = services(cx).library.read(cx).liked().collect();
        fastrand::shuffle(&mut liked);
        liked.truncate(LIKE);
        if liked.is_empty() {
            toast(cx, Toast::new(text::no_likes()));
            return false;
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
    true
}

/// What a dislike can be about.
pub type Reasons = Entity<Asked<Vec<DislikeReason>>>;

/// They are asked for before the menu opens, for a menu cannot wait. One that is
/// open by then gets them when they are there.
pub fn dislike_reasons<V: 'static>(song: SongId, met: MetIn, cx: &mut Context<V>) -> Reasons {
    let ask = move |service: &Arc<dyn Backend>| service.dislike_reasons(song, met);
    let reasons = cx.new(|cx| Asked::fleeting(ask, cx));
    cx.observe(&reasons, |_, _, cx| {
        cx.defer(|cx| navigator::in_window(cx, refresh_menu));
    })
    .detach();
    reasons
}

/// The menu that asks for the reason.
pub fn reasons_menu(
    reasons: &Reasons,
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
            .item(MenuItem::new(common::not_loaded()).disabled(true))
            .item(
                MenuItem::new(common::retry())
                    .icon(IconName::RotateCw)
                    .stays()
                    .on_select(move |_, cx| {
                        reasons.update(cx, |reasons, cx| reasons.again(cx));
                    }),
            );
    }
    menu.item(MenuItem::new(text::reasons_loading()).disabled(true))
}

/// Tells the service, goes on to the next one, and lets the user take it back.
pub fn dislike(reason: DislikeReason, cx: &mut App) {
    let Some(disliked) = song(cx) else {
        return;
    };
    let (is_undoable, about) = (reason.undoable, reason.about);
    let turn = |way, cx: &mut App| {
        let song = song(cx);
        cx.default_global::<About>().way = song.map(|song| (song, way));
    };
    turn(Way::Disliked, cx);
    if !services(cx).engine.player().dislike(reason) {
        turn(Way::On, cx);
        return;
    }
    let said = match about {
        _ if !is_undoable => text::song_rests(),
        DislikeAbout::Song => text::song_banned(),
        DislikeAbout::Artist => text::artist_banned(),
    };
    let said = Toast::new(said).icon(IconName::ThumbsDown);
    toast(
        cx,
        if is_undoable {
            said.action(common::undo(), move |_, cx| {
                turn(Way::Back, cx);
                if !services(cx).engine.player().undo_dislike(disliked) {
                    turn(Way::On, cx);
                }
            })
        } else {
            said
        },
    );
}

/// The same where nobody can be asked for the reason.
pub fn dislike_song(cx: &mut App) {
    let Some(disliked) = song(cx) else {
        return;
    };
    let reasons = services(cx).ask(|it| it.dislike_reasons(disliked, MetIn::Roam));
    cx.spawn(async move |cx| {
        // The first one is about the song alone.
        let reason = reasons.await.ok().and_then(|all| all.into_iter().next());
        cx.update(|cx| {
            if let Some(reason) = reason.filter(|_| song(cx) == Some(disliked)) {
                services(cx).engine.player().dislike(reason);
            }
        });
    })
    .detach();
}
