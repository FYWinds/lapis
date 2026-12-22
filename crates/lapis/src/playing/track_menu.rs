//! What can be done with a track of the queue.

use std::sync::Arc;

use gpui::{App, WeakEntity, Window};
use lapis_model::{Episode, Song, Track};
use lapis_player::queue::Section;
use lapis_ui::{IconName, Menu, MenuItem};

use crate::desktop::mini;
use crate::playing::controls::sleep_menu;
use crate::playing::queue_pane::QueuePane;
use crate::playing::transport::{player, queue};
use crate::services::services;
use crate::shell::navigator;
use crate::shell::route::Route;
use crate::things::song_actions::{self, Pick};

fn song_of(track: Track, cx: &App) -> Option<Arc<Song>> {
    match track {
        Track::Song(id) => {
            let services = services(cx);
            let known = services.songs.read(cx).song(id);
            // The catalogue is empty before its first answer, and once the
            // account changed. What plays is known all the same.
            let playing = services.playback.read(cx).song();
            known
                .or_else(|| playing.filter(|song| song.id == id))
                .cloned()
        }
        Track::File(id) => services(cx).engine.local_song(id).map(Arc::new),
        Track::Episode(_) => None,
    }
}

/// Adds what is the same for every track. `episode` is the one it is, if it is
/// one and known.
fn about(menu: Menu, track: Track, episode: Option<Arc<Episode>>, cx: &App) -> Menu {
    if let Some(episode) = episode {
        let (id, podcast) = (episode.id, episode.podcast.id);
        return menu
            .item(
                MenuItem::new("复制链接")
                    .icon(IconName::Link)
                    .on_select(move |_, cx| {
                        song_actions::copy_link("program", episode.id.0, &episode.title, cx);
                    }),
            )
            .separator()
            .item(
                MenuItem::new("查看这一期")
                    .icon(IconName::Info)
                    .on_select(move |_, cx| navigator::go(Route::Episode(id), cx)),
            )
            .item(
                MenuItem::new("查看播客")
                    .icon(IconName::Podcast)
                    .on_select(move |_, cx| navigator::go(Route::Podcast(podcast), cx)),
            );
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

/// Of the track that plays, also behind the three dots and at the player bar. For an episode it has
/// the ways to the ones beside it, whose places the leaps took.
pub fn current(_: &mut Window, cx: &mut App) -> Menu {
    let playback = services(cx).playback.read(cx);
    let Some(track) = playback.track() else {
        return Menu::new();
    };
    let episode = playback.episode().cloned();
    if episode.is_none() {
        let sleep = MenuItem::new("定时关闭").icon(IconName::Timer);
        return about(Menu::new(), track, None, cx)
            .item(sleep.submenu(sleep_menu(cx)))
            .separator()
            .item(mini_player(cx));
    }
    let menu = Menu::new()
        .item(
            MenuItem::new("上一期")
                .icon(IconName::SkipBackFilled)
                .disabled(queue(cx).preceding().is_none())
                .on_select(|_, cx| player(cx).previous()),
        )
        .item(
            MenuItem::new("下一期")
                .icon(IconName::SkipForwardFilled)
                .disabled(queue(cx).following().is_none())
                .on_select(|_, cx| player(cx).next()),
        )
        .separator();
    about(menu, track, episode, cx)
        .separator()
        .item(mini_player(cx))
}

fn mini_player(cx: &App) -> MenuItem {
    let label = match mini::window(cx) {
        Some(_) => "关闭迷你播放器",
        None => "打开迷你播放器",
    };
    MenuItem::new(label)
        .icon(IconName::PictureInPicture)
        .on_select(|_, cx| mini::toggle(cx))
}

/// Of a track that is to come.
pub fn queued(
    pane: WeakEntity<QueuePane>,
    key: (Section, Track),
    _: &mut Window,
    cx: &mut App,
) -> Menu {
    let is_first = pane.read_with(cx, |pane, _| pane.is_first(key));
    let episode = match key.1 {
        Track::Episode(id) => services(cx).episodes.read(cx).item(id).cloned(),
        Track::Song(_) | Track::File(_) => None,
    };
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

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use gpui::TestAppContext;
    use lapis_model::{Origin, Scene, SongId};
    use lapis_player::queue::Source;

    use super::*;
    use crate::made_up::{self, until};
    use crate::services;

    #[gpui::test]
    fn the_song_that_plays_keeps_its_menu_when_the_account_changes(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let track = Track::Song(SongId(100_001));
        let source = Source {
            origin: Origin::Other,
            name: "list".into(),
            scene: Scene::Elsewhere,
        };
        let playback = cx.read(|cx| services::services(cx).playback.clone());
        playback.update(cx, |playback, cx| {
            playback.play_list(vec![track.into()], Some(0), source, cx);
        });
        until(cx, "the song", |cx| song_of(track, cx).is_some());

        cx.update(|cx| {
            services::reload(cx);
            assert!(song_of(track, cx).is_some());
        });
    }
}
