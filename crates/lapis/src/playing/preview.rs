//! Playing a song for a moment in place of the queue.

use gpui::App;
use lapis_model::{Error, SongId, Track};
use lapis_player::{Preview, PreviewStart};
use lapis_ui::{IconName, Toast, toast};

use crate::data::own_files::blocked;
use crate::services::services;
use crate::text::playing as text;
use crate::things::song_actions::Pick;
use crate::words;

/// Plays a song from its chorus until the returned value is dropped. `around`
/// returns the songs that may follow. Returns `None` and tells the user why if the
/// song cannot be played.
pub fn begin(
    pick: &Pick,
    around: impl FnOnce(&App) -> Vec<SongId>,
    cx: &mut App,
) -> Option<Preview> {
    if let Some(why) = blocked(pick.track, &pick.song, cx) {
        toast(cx, Toast::new(words::blocked(why)).icon(IconName::Ban));
        return None;
    }
    let start = match pick.id() {
        Some(id) => chorus(id, around, cx),
        None => PreviewStart::Chorus(Box::pin(async { None })),
    };
    Some(services(cx).engine.player().preview(pick.track, start))
}

/// Starts a preview at the chorus of a song. `around` is only called if songs have
/// to be requested, and at most [`TOGETHER`] of its songs are used.
pub fn chorus(
    song: SongId,
    around: impl FnOnce(&App) -> Vec<SongId>,
    cx: &mut App,
) -> PreviewStart {
    let choruses = services(cx).choruses.clone();
    if let Some(start) = choruses.read(cx).known_start(song) {
        return start;
    }
    let around = around(cx);
    choruses.update(cx, |choruses, cx| choruses.start_of(song, around, cx))
}

/// Whether this kind of track can be previewed.
pub fn is_possible(track: Track) -> bool {
    !matches!(track, Track::Episode(_))
}

pub fn failed(error: &Error) -> Toast {
    words::failed(text::not_previewed(), error)
}
