//! Local files of songs and episodes of the service. They are played from disk,
//! regardless of whether the service allows playback.

use gpui::App;
use lapis_model::{Block, Playability, Song, Track};
use lapis_ui::OnDisk;

use crate::engine::OwnFile;
use crate::services::services;

/// Notifies when the local files change.
pub struct OwnFiles;

fn file_of(track: Track, cx: &App) -> Option<OwnFile> {
    let services = services(cx);
    if services.is_example() {
        return None;
    }
    services.engine.file_of(track)
}

/// The icon for a local file, in a list.
pub fn on_disk(track: Track, cx: &App) -> Option<OnDisk> {
    file_of(track, cx).map(|file| match file {
        OwnFile::Download(_) => OnDisk::Downloaded,
        OwnFile::Library(_) => OnDisk::InFolder,
    })
}

/// Why a track cannot be played. `None` if there is a local file.
pub fn blocked(track: Track, song: &Song, cx: &App) -> Option<Block> {
    match song.access.play {
        Playability::Blocked(why) => file_of(track, cx).is_none().then_some(why),
        Playability::Playable => None,
    }
}
