//! The list of all charts, which several pages show. Charts are playlists: that
//! they are more is known from here.

use std::collections::HashSet;

use gpui::{App, AppContext as _, Context, Entity};
use lapis_model::{Chart, ChartGroup, Phase, PlaylistId};
use lapis_store::CacheKey;

use crate::data::asked::{Asked, HOUR};
use crate::services::services;
use crate::shell::route::Route;

#[derive(Default)]
pub struct Charts {
    known: HashSet<PlaylistId>,
    all: Option<Entity<Asked<Vec<ChartGroup>>>>,
}

impl Charts {
    /// Those of the last time are charts, also before anybody asks for the
    /// list.
    pub fn recall(&mut self, cx: &mut Context<Self>) {
        let kept = services(cx).engine.profile().cached(CacheKey::charts());
        cx.spawn(async move |this, cx| {
            if let Ok(Some(kept)) = kept.await {
                let _ = this.update(cx, |this, _| this.know(&kept.value));
            }
        })
        .detach();
    }

    /// The list, for a page that opens: what is known of it is asked for anew.
    pub fn ask(&mut self, cx: &mut Context<Self>) -> Entity<Asked<Vec<ChartGroup>>> {
        if let Some(all) = &self.all {
            if !matches!(all.read(cx).load().phase(), Phase::Loading) {
                all.update(cx, |all, cx| all.again(cx));
            }
            return all.clone();
        }
        let all = cx.new(|cx| Asked::lasting(HOUR, CacheKey::charts, |it| it.charts(), cx));
        cx.observe(&all, |this, all, cx| {
            if let Some(groups) = all.read(cx).value() {
                this.know(groups);
            }
        })
        .detach();
        self.all.insert(all).clone()
    }

    /// The list is that of an account that left.
    pub fn forget(&mut self) {
        self.all = None;
    }

    fn know(&mut self, groups: &[ChartGroup]) {
        self.known.extend(all(groups).map(|chart| chart.id));
    }

    /// One that is not in the list.
    pub fn note(&mut self, id: PlaylistId) {
        self.known.insert(id);
    }
}

pub fn all(groups: &[ChartGroup]) -> impl Iterator<Item = &Chart> {
    groups.iter().flat_map(|group| &group.charts)
}

/// The page of a playlist, which for a chart is another one.
pub fn playlist_route(id: PlaylistId, cx: &App) -> Route {
    if services(cx).charts.read(cx).known.contains(&id) {
        Route::Chart(id)
    } else {
        Route::Playlist(id)
    }
}
