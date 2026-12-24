//! Lists with episodes of several podcasts: search results and play history.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, IntoElement, SharedString};
use lapis_model::{Episode, EpisodeId, Track};
use lapis_player::queue::Source;
use lapis_ui::format::{Calendar, count};
use lapis_ui::{Cell, Menu, TrackColumn, TrackRow};

use crate::services::services;
use crate::shell::navigator;
use crate::shell::route::Route;
use crate::song_list::{Drawn, Kind, Start};
use crate::things::episodes;
use crate::things::song_actions::Pick;

/// Keeps the episode data that rows need in addition to the usual song data.
#[derive(Clone)]
pub struct Episodes {
    all: Rc<RefCell<HashMap<EpisodeId, Arc<Episode>>>>,
    source: Source,
}

impl Episodes {
    pub fn new(source: Source) -> Self {
        Self {
            all: Rc::default(),
            source,
        }
    }

    pub fn add<'a>(&self, episodes: impl IntoIterator<Item = &'a Episode>) {
        let mut all = self.all.borrow_mut();
        for episode in episodes {
            all.entry(episode.id)
                .or_insert_with(|| Arc::new(episode.clone()));
        }
    }

    fn get(&self, track: Track) -> Option<Arc<Episode>> {
        match track {
            Track::Episode(id) => self.all.borrow().get(&id).cloned(),
            Track::Song(_) | Track::File(_) => None,
        }
    }
}

impl Kind for Episodes {
    fn dress(&self, row: TrackRow, drawn: &Drawn<'_>, cx: &mut App) -> TrackRow {
        let Some(episode) = self.get(drawn.track) else {
            return row;
        };
        let id = episode.id;
        let listened = services(cx).listened.clone();
        listened.update(cx, |listened, cx| listened.want([id], cx));
        let mut row = row
            .under(episodes::podcast_link(&episode).into_any_element())
            .cell(TrackColumn::Plays, count(episode.play_count))
            .on_title(move |_, _, cx| navigator::go(Route::Episode(id), cx));
        if let Some(day) = episodes::date(&episode, &Calendar::now()) {
            row = row.cell(TrackColumn::Published, day);
        }
        if let Some(mark) = listened.read(cx).mark(id, cx) {
            row = row.cell(TrackColumn::Heard, Cell::Any(mark.into_any_element()));
        }
        if let Some(badge) = episodes::badge(&episode) {
            row = row.mark(badge, None::<SharedString>);
        }
        match episodes::blocked(&episode, cx) {
            Some(why) => row.blocked(why),
            None => row,
        }
    }

    fn stops(&self, track: Track, cx: &mut App) -> bool {
        (self.get(track)).is_some_and(|episode| episodes::stops(&episode, cx))
    }

    fn menu(&self, picks: Vec<Pick>, start: Start, cx: &mut App) -> Menu {
        let episodes: Vec<_> = (picks.iter())
            .filter_map(|pick| self.get(pick.track))
            .collect();
        if episodes.is_empty() {
            return Menu::new();
        }
        episodes::menu(episodes, self.source.clone(), start, cx)
    }
}
