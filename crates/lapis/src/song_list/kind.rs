//! Lists whose rows are more than songs of the catalogue: files, episodes.
//! Such a page has the last word on how its rows look and what they do.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui::{App, Entity};
use lapis_model::{Song, SongId, Track};
use lapis_ui::{IconName, Menu, TrackRow};

use super::{SongList, row};
use crate::account::{self, Act};
use crate::dialogs;
use crate::services::services;
use crate::song_actions::{Pick, like};

/// Starts what a menu is about.
pub type Start = Rc<dyn Fn(&mut App)>;

/// The songs of such a list come with its entries and are not looked up. The
/// row has the cover, the title, the album and the length by itself.
pub trait Kind {
    fn dress(&self, row: TrackRow, drawn: &Drawn<'_>, cx: &mut App) -> TrackRow;

    /// Asked before a row is played that does not play already. With `true`
    /// there is nothing to play, and the user was told why.
    fn stops(&self, _track: Track, _cx: &mut App) -> bool {
        false
    }

    /// For one row or several. What is the same for every list comes after it.
    fn menu(&self, picks: Vec<Pick>, start: Start, cx: &mut App) -> Menu;
}

/// The row that is being drawn.
pub struct Drawn<'a> {
    pub(super) list: &'a Entity<SongList>,
    pub(super) entry: u32,
    pub track: Track,
    pub song: &'a Arc<Song>,
}

impl Drawn<'_> {
    /// The artists, each leading to their page if they have one.
    pub fn artists(&self, row: TrackRow) -> TrackRow {
        row::artists(row, self.song)
    }

    /// The heart of the song this is in the catalogue.
    pub fn heart(&self, row: TrackRow, id: SongId, cx: &App) -> TrackRow {
        let liked = services(cx).library.read(cx).is_liked(id);
        let (list, entry) = (self.list.clone(), self.entry);
        row.liked(liked)
            .on_like(account::locked(Act::Like, cx), move |_, _, cx| {
                list.update(cx, |list, _| list.popped = Some((entry, Instant::now())));
                like(id, !liked, cx);
            })
    }

    /// The button that puts this song of the catalogue into a playlist.
    pub fn keep(&self, row: TrackRow, id: SongId, cx: &App) -> TrackRow {
        row.act(
            "keep",
            IconName::ListPlus,
            "收藏到歌单",
            account::locked(Act::Keep, cx),
            move |_, _, cx| dialogs::collect(vec![id], cx),
        )
    }

    /// What is in the row above, if there is one.
    pub fn before(&self, cx: &App) -> Option<Track> {
        let list = self.list.read(cx);
        let above = list.row_of(self.entry)?.checked_sub(1)?;
        Some(list.entries[*list.view.get(above)? as usize].track)
    }
}

type OnPicked = Rc<dyn Fn(Vec<Pick>, &mut App)>;

/// A button on the bar for several rows.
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
