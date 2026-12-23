//! The files on this machine of songs and episodes of the service: they play
//! from there, whatever the service says about them.

use gpui::App;
use lapis_model::{Block, Playability, Song, Track};
use lapis_ui::OnDisk;

use crate::engine::OwnFile;
use crate::services::services;

/// Notifies when there are others than before.
pub struct OwnFiles;

fn file_of(track: Track, cx: &App) -> Option<OwnFile> {
    let services = services(cx);
    if services.is_example() {
        return None;
    }
    services.engine.file_of(track)
}

/// The sign for it, in a list.
pub fn on_disk(track: Track, cx: &App) -> Option<OnDisk> {
    file_of(track, cx).map(|file| match file {
        OwnFile::Download(_) => OnDisk::Downloaded,
        OwnFile::Library(_) => OnDisk::InFolder,
    })
}

/// What keeps something from playing.
pub fn blocked(track: Track, song: &Song, cx: &App) -> Option<Block> {
    match song.access.play {
        Playability::Blocked(why) => file_of(track, cx).is_none().then_some(why),
        Playability::Playable => None,
    }
}
