//! Lists whose rows are not just catalog songs, such as files and episodes.
//! Their pages customize how rows look and what they do.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, Entity};
use lapis_model::{Song, SongId, Track};
use lapis_ui::{IconName, Menu, TrackRow};

use super::SongList;
use crate::dialogs;
use crate::services::services;
use crate::shell::account::{self, Act};
use crate::text::common;
use crate::things::song_actions::{Pick, like};
use crate::things::song_marks;

/// Plays the rows a menu was opened for.
pub type Start = Rc<dyn Fn(&mut App)>;

/// Songs in such a list come with its entries and are not looked up. The cover,
/// title, album and duration are already set on the row.
pub trait Kind {
    fn dress(&self, row: TrackRow, drawn: &Drawn<'_>, cx: &mut App) -> TrackRow;

    /// Called before playing a row that is not the current track. Returns
    /// `true` if it cannot be played and the user has been told why.
    fn stops(&self, _track: Track, _cx: &mut App) -> bool {
        false
    }

    /// The menu for one or more rows. Items common to all lists are appended.
    fn menu(&self, picks: Vec<Pick>, start: Start, cx: &mut App) -> Menu;
}

/// The row being drawn.
pub struct Drawn<'a> {
    pub(super) list: &'a Entity<SongList>,
    pub(super) entry: u32,
    pub track: Track,
    pub song: &'a Arc<Song>,
}

impl Drawn<'_> {
    /// Adds the artists, each linked to their page if they have one.
    pub fn artists(&self, row: TrackRow, cx: &App) -> TrackRow {
        row.artists(song_marks::artists(self.song, cx))
    }

    /// Adds the like button for the matching catalog song.
    pub fn heart(&self, row: TrackRow, id: SongId, cx: &App) -> TrackRow {
        let liked = services(cx).library.read(cx).is_liked(id);
        row.liked(liked)
            .on_like(account::locked(Act::Like, cx), move |_, cx| {
                like(id, !liked, cx);
            })
    }

    /// Adds the button that saves the matching catalog song to a playlist.
    pub fn keep(&self, row: TrackRow, id: SongId, cx: &App) -> TrackRow {
        row.act(
            "keep",
            IconName::ListPlus,
            common::save_to_playlist(),
            account::locked(Act::Keep, cx),
            move |_, _, cx| dialogs::collect(vec![id], cx),
        )
    }

    /// The track in the row above, if there is one.
    pub fn before(&self, cx: &App) -> Option<Track> {
        let list = self.list.read(cx);
        let above = list.row_of(self.entry)?.checked_sub(1)?;
        Some(list.entries[*list.view.get(above)? as usize].track)
    }
}

type OnPicked = Rc<dyn Fn(Vec<Pick>, &mut App)>;

/// A button on the batch bar.
#[derive(Clone)]
pub enum BatchAct {
    Play,
    Next,
    Keep,
    Download,
    Own {
        id: &'static str,
        icon: IconName,
        label: &'static str,
        run: OnPicked,
    },
}
