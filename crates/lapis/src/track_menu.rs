//! What can be done with a track of the queue.

use std::sync::Arc;

use gpui::{App, WeakEntity, Window};
use lapis_model::{Episode, Song, Track};
use lapis_player::queue::Section;
use lapis_ui::{IconName, Menu, MenuItem};

use crate::queue_pane::QueuePane;
use crate::services::services;
use crate::song_actions::{self, Pick};

fn song_of(track: Track, cx: &App) -> Option<Arc<Song>> {
    match track {
        Track::Song(id) => services(cx).songs.read(cx).song(id).cloned(),
        Track::File(id) => services(cx).engine.local_song(id).map(Arc::new),
        Track::Episode(_) => None,
    }
}

/// Adds what is the same for every track. `episode` is the one it is, if it is
/// one and known.
fn about(menu: Menu, track: Track, episode: Option<Arc<Episode>>, cx: &App) -> Menu {
    if let Some(episode) = episode {
        return menu.item(MenuItem::new("复制链接").icon(IconName::Link).on_select(
            move |_, cx| {
                song_actions::copy_link("program", episode.id.0, &episode.title, cx);
            },
        ));
    }
    match song_of(track, cx) {
        Some(song) => {
            let pick = Pick {
                track,
                song,
                podcast: None,
            };
            song_actions::about(menu, &[pick], cx)
        }
        None => menu,
    }
}

/// Of the track that plays, also behind the three dots.
pub fn current(_: &mut Window, cx: &mut App) -> Menu {
    let playback = services(cx).playback.read(cx);
    match playback.track() {
        Some(track) => about(Menu::new(), track, playback.episode().cloned(), cx),
        None => Menu::new(),
    }
}

/// Of a track that is to come.
pub fn queued(
    pane: WeakEntity<QueuePane>,
    key: (Section, Track),
    _: &mut Window,
    cx: &mut App,
) -> Menu {
    let is_first = pane.read_with(cx, |pane, _| pane.is_first(key));
    let episode = pane.read_with(cx, |pane, _| pane.episode(key.1));
    let episode = episode.ok().flatten();
    let (play, remove) = (pane.clone(), pane.clone());
    let menu = Menu::new()
        .item(
            MenuItem::new("播放")
                .icon(IconName::Play)
                .on_select(move |_, cx| {
                    let _ = play.update(cx, |pane, cx| pane.play(key, cx));
                }),
        )
        .item(
            MenuItem::new("移到最前")
                .icon(IconName::ArrowUp)
                .disabled(is_first.unwrap_or(true))
                .on_select(move |_, cx| {
                    let _ = pane.update(cx, |pane, cx| pane.move_first(key, cx));
                }),
        )
        .separator();
    about(menu, key.1, episode, cx).separator().item(
        MenuItem::new("从队列移除")
            .icon(IconName::X)
            .danger()
            .on_select(move |_, cx| {
                let _ = remove.update(cx, |pane, cx| pane.remove(key, cx));
            }),
    )
}
