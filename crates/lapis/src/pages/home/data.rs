//! What the home pages are made of. All of them are put together from the same
//! answers, so changing between them asks for nothing twice.

use std::collections::HashMap;

use gpui::{App, AppContext as _, Context, Entity, Subscription};
use lapis_model::{
    Album, AlbumId, AlbumSummary, ChartGroup, DailySong, Episode, EpisodeOrder, Error, Feature,
    HomeContent, HomeKind, HomeSection, Page, Playlist, PlaylistCard, PlaylistId, PodcastId,
    PodcastSummary, Song,
};
use lapis_store::{CacheKey, UnfinishedEpisode};
use lapis_ui::{Toast, toast};

use crate::asked::Asked;
use crate::services::services;

type Section = Entity<Asked<Option<HomeSection>>>;

#[derive(Default)]
pub struct HomeData {
    sections: HashMap<HomeKind, Section>,
    charts: Option<Entity<Asked<Vec<ChartGroup>>>>,
    daily: Option<Entity<Asked<Vec<DailySong>>>>,
    albums: HashMap<AlbumId, Entity<Asked<Album>>>,
    playlists: HashMap<PlaylistId, Entity<Asked<Playlist>>>,
    episodes: HashMap<PodcastId, Entity<Asked<Page<Episode>>>>,
    /// Episodes that were left in the middle, the latest first. `None` until
    /// that is known.
    pub unfinished: Option<Vec<UnfinishedEpisode>>,
    /// Waits for another batch.
    another: HashMap<HomeKind, Subscription>,
}

impl HomeData {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut this = Self::default();
        this.look_back(cx);
        this
    }

    /// Reads again what was not heard to its end.
    pub fn look_back(&mut self, cx: &mut Context<Self>) {
        let unfinished = services(cx).engine.profile().unfinished_episodes(20);
        cx.spawn(async move |this, cx| {
            let unfinished = unfinished.await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                this.unfinished = Some(unfinished);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn section(&mut self, kind: HomeKind, cx: &mut Context<Self>) -> Section {
        let new = |cx: &mut Context<Self>| {
            let section = cx.new(|cx| {
                Asked::new(
                    move || CacheKey::home(kind),
                    move |service| service.home_section(kind),
                    cx,
                )
            });
            cx.observe(&section, |_, _, cx| cx.notify()).detach();
            section
        };
        let section = self.sections.entry(kind).or_insert_with(|| new(cx));
        section.clone()
    }

    pub fn charts(&mut self, cx: &mut Context<Self>) -> Entity<Asked<Vec<ChartGroup>>> {
        let charts = self.charts.get_or_insert_with(|| {
            let charts = cx.new(|cx| Asked::new(CacheKey::charts, |service| service.charts(), cx));
            cx.observe(&charts, |_, _, cx| cx.notify()).detach();
            charts
        });
        charts.clone()
    }

    pub fn daily(&mut self, cx: &mut Context<Self>) -> Entity<Asked<Vec<DailySong>>> {
        let daily = self.daily.get_or_insert_with(|| {
            let daily = cx.new(crate::days::songs);
            cx.observe(&daily, |_, _, cx| cx.notify()).detach();
            daily
        });
        daily.clone()
    }

    pub fn album(&mut self, id: AlbumId, cx: &mut Context<Self>) -> Entity<Asked<Album>> {
        let album = self.albums.entry(id).or_insert_with(|| {
            let ask = move || CacheKey::album(id);
            let album = cx.new(|cx| Asked::new(ask, move |service| service.album(id), cx));
            cx.observe(&album, |_, _, cx| cx.notify()).detach();
            album
        });
        album.clone()
    }

    pub fn playlist(&mut self, id: PlaylistId, cx: &mut Context<Self>) -> Entity<Asked<Playlist>> {
        let playlist = self.playlists.entry(id).or_insert_with(|| {
            let playlist = cx.new(|cx| Asked::fleeting(move |service| service.playlist(id), cx));
            cx.observe(&playlist, |_, _, cx| cx.notify()).detach();
            playlist
        });
        playlist.clone()
    }

    pub fn episodes(
        &mut self,
        id: PodcastId,
        cx: &mut Context<Self>,
    ) -> Entity<Asked<Page<Episode>>> {
        let episodes = self.episodes.entry(id).or_insert_with(|| {
            let episodes = cx.new(|cx| {
                Asked::new(
                    move || CacheKey::podcast_episodes(id),
                    move |service| service.podcast_episodes(id, EpisodeOrder::Latest, None),
                    cx,
                )
            });
            cx.observe(&episodes, |_, _, cx| cx.notify()).detach();
            episodes
        });
        episodes.clone()
    }

    // As far as they are there.

    pub fn content(&self, kind: HomeKind, cx: &App) -> Option<HomeSection> {
        self.sections.get(&kind)?.read(cx).value()?.clone()
    }

    pub fn features(&self, cx: &App) -> Vec<Feature> {
        match self.content(HomeKind::Today, cx) {
            Some(HomeSection {
                content: HomeContent::Features(features),
                ..
            }) => features,
            _ => Vec::new(),
        }
    }

    pub fn cards(&self, cx: &App) -> Vec<PlaylistCard> {
        match self.content(HomeKind::Playlists, cx) {
            Some(HomeSection {
                content: HomeContent::Playlists(cards),
                ..
            }) => cards,
            _ => Vec::new(),
        }
    }

    pub fn releases(&self, cx: &App) -> (Vec<Song>, Vec<AlbumSummary>) {
        match self.content(HomeKind::NewReleases, cx) {
            Some(HomeSection {
                content: HomeContent::Releases { songs, albums },
                ..
            }) => (songs, albums),
            _ => (Vec::new(), Vec::new()),
        }
    }

    pub fn podcasts(&self, cx: &App) -> Vec<PodcastSummary> {
        match self.content(HomeKind::Podcasts, cx) {
            Some(HomeSection {
                content: HomeContent::Podcasts(podcasts),
                ..
            }) => podcasts,
            _ => Vec::new(),
        }
    }

    pub fn groups(&self, cx: &App) -> Vec<ChartGroup> {
        let charts = self.charts.as_ref();
        let groups = charts.and_then(|charts| charts.read(cx).value().cloned());
        groups.unwrap_or_default()
    }

    /// How asking for some of it went so far.
    pub fn progress(&self, kinds: &[HomeKind], cx: &App) -> Progress {
        let mut progress = Progress::default();
        for kind in kinds {
            if let Some(section) = self.sections.get(kind) {
                let load = section.read(cx).load();
                let has = load.value().is_some_and(Option::is_some);
                progress.count(has, load.value().is_some(), load.error());
            }
        }
        if let Some(daily) = &self.daily {
            let load = daily.read(cx).load();
            let has = load.value().is_some_and(|songs| !songs.is_empty());
            progress.count(has, load.value().is_some(), load.error());
        }
        if let Some(charts) = &self.charts {
            let load = charts.read(cx).load();
            let has = load.value().is_some_and(|groups| !groups.is_empty());
            progress.count(has, load.value().is_some(), load.error());
        }
        progress
    }

    /// Asks again for everything that could not be had.
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        for section in self.sections.values() {
            section.update(cx, |section, cx| {
                if section.load().error().is_some() {
                    section.again(cx);
                }
            });
        }
        if let Some(charts) = &self.charts {
            charts.update(cx, |charts, cx| {
                if charts.load().error().is_some() {
                    charts.again(cx);
                }
            });
        }
        if let Some(daily) = &self.daily {
            daily.update(cx, |daily, cx| {
                if daily.load().error().is_some() {
                    daily.again(cx);
                }
            });
        }
        self.albums.clear();
        self.playlists.clear();
        self.episodes.clear();
        cx.notify();
    }

    pub fn awaits_another(&self, kind: HomeKind) -> bool {
        self.another.contains_key(&kind)
    }

    /// Asks for another batch, and says so if there is none.
    pub fn another(&mut self, kind: HomeKind, cx: &mut Context<Self>) {
        let section = self.section(kind, cx);
        let before = section.read(cx).value().cloned();
        section.update(cx, |section, cx| section.again(cx));
        let waiting = cx.subscribe(
            &section,
            move |this, section, _: &crate::asked::Answered, cx| {
                this.another.remove(&kind);
                cx.notify();
                let section = section.read(cx);
                if section.load().error().is_none() && section.value() == before.as_ref() {
                    toast(cx, Toast::new("没有更多了"));
                }
            },
        );
        self.another.insert(kind, waiting);
    }
}

#[derive(Default)]
pub struct Progress {
    /// Something is there to be shown.
    pub has_some: bool,
    /// Not everything was answered.
    pub is_waiting: bool,
    pub error: Option<Error>,
}

impl Progress {
    fn count(&mut self, has: bool, answered: bool, error: Option<&Error>) {
        self.has_some |= has;
        self.is_waiting |= !answered && error.is_none();
        if let (false, Some(error)) = (answered, error) {
            self.error.get_or_insert_with(|| error.clone());
        }
    }
}
