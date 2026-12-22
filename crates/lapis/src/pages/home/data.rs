//! What the home pages are made of. All of them are put together from the same
//! answers, so changing between them asks for nothing twice.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, AppContext as _, Context, Entity, Subscription};
use lapis_model::{
    Album, AlbumId, AlbumSummary, Answer, ArtistId, ArtistSummary, Backend, Chart, ChartEntry,
    ChartGroup, DailySong, Episode, EpisodeOrder, Error, Feature, HomeContent, HomeKind,
    HomeSection, LastRank, Page, Playlist, PlaylistCard, PlaylistId, PlaylistSummary, Podcast,
    PodcastId, Result, Song, SongId, TagGroup, Track,
};
use lapis_store::{CacheKey, ListProgress, SongPlays, UnfinishedEpisode};
use lapis_ui::{Toast, toast};

use crate::asked::Asked;
use crate::days;
use crate::services::services;

type Section = Entity<Asked<Option<HomeSection>>>;

/// How many days are looked back at, two weeks to be compared.
pub const DAYS: usize = 14;

/// How many songs of a list are asked for with it. No place shows more.
const FIRST: usize = 30;

/// What was heard on this machine.
#[derive(Default)]
pub struct Past {
    pub lists: Vec<ListProgress>,
    /// How long on each day, today last.
    pub days: [Duration; DAYS],
    /// The songs that were played most in the last seven of them.
    pub top: Vec<SongPlays>,
}

#[derive(Default)]
pub struct HomeData {
    sections: HashMap<HomeKind, Section>,
    charts: Option<Entity<Asked<Vec<ChartGroup>>>>,
    daily: Option<Entity<Asked<Vec<DailySong>>>>,
    albums: HashMap<AlbumId, Entity<Asked<Album>>>,
    playlists: HashMap<PlaylistId, Entity<Asked<Playlist>>>,
    podcasts: HashMap<PodcastId, Entity<Asked<Podcast>>>,
    episodes: HashMap<PodcastId, Entity<Asked<Page<Episode>>>>,
    /// Episodes that were left in the middle, the latest first. `None` until
    /// that is known.
    pub unfinished: Option<Vec<UnfinishedEpisode>>,
    /// The rest of what this machine remembers.
    pub past: Option<Past>,
    updates: Option<Entity<Asked<Page<Episode>>>>,
    similar: HashMap<ArtistId, Entity<Asked<Vec<ArtistSummary>>>>,
    tagged: HashMap<Arc<str>, Entity<Asked<Vec<PlaylistSummary>>>>,
    songs_like: HashMap<SongId, Entity<Asked<Vec<Song>>>>,
    tags: Option<Entity<Asked<Vec<Arc<str>>>>>,
    /// Waits for another batch.
    another: HashMap<HomeKind, Subscription>,
}

/// The service sends lists of others without a single song.
async fn with_first_songs(backend: Arc<dyn Backend>, id: PlaylistId) -> Result<Playlist> {
    let mut playlist = backend.playlist(id).await?;
    if playlist.songs.is_empty() && !playlist.entries.is_empty() {
        let first = playlist.entries.iter().take(FIRST);
        let ids = first.map(|entry| entry.song).collect();
        playlist.songs = backend.songs(ids).await?;
    }
    Ok(playlist)
}

/// The songs that are known, each with its place and the one before. What the
/// service no longer has is left out, and leaves its place empty.
pub fn ranked(playlist: &Playlist) -> impl Iterator<Item = (u32, LastRank, &Song)> {
    let mut songs = playlist.songs.iter().peekable();
    (1..)
        .zip(&*playlist.entries)
        .filter_map(move |(rank, entry)| {
            let song = songs.next_if(|song| song.id == entry.song)?;
            Some((rank, entry.last_rank, song))
        })
}

pub fn chart_entry(rank: u32, last_rank: LastRank, song: &Song) -> ChartEntry {
    let names: Vec<&str> = song.artists.iter().map(|artist| &*artist.name).collect();
    ChartEntry {
        song: song.id,
        title: song.title.clone(),
        artists: names.join("/").into(),
        artwork: song.album.artwork.clone(),
        rank,
        last_rank,
    }
}

impl HomeData {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut this = Self::default();
        this.look_back(cx);
        this
    }

    /// Reads again what was not heard to its end.
    pub fn look_back(&mut self, cx: &mut Context<Self>) {
        let profile = services(cx).engine.profile();
        let unfinished = profile.unfinished_episodes(20);
        let lists = profile.lists(20);
        let midnights: Vec<i64> = days::midnights(DAYS);
        let week = midnights[DAYS - 7]..midnights[DAYS];
        let (time, top) = (
            profile.listening_time(midnights),
            profile.most_played(week, 20),
        );
        cx.spawn(async move |this, cx| {
            let unfinished = unfinished.await.unwrap_or_default();
            let past = Past {
                lists: lists.await.unwrap_or_default(),
                days: (time.await.ok())
                    .and_then(|days| days.try_into().ok())
                    .unwrap_or_default(),
                top: top.await.unwrap_or_default(),
            };
            #[cfg(feature = "devtools")]
            let (past, unfinished) = match crate::fixtures::past() {
                Some((lists, days, top, episodes))
                    if past.lists.is_empty() && past.top.is_empty() =>
                {
                    (Past { lists, days, top }, episodes)
                }
                _ => (past, unfinished),
            };
            let _ = this.update(cx, |this, cx| {
                // Their lengths, and what they are called.
                let left = past.lists.iter().filter_map(|list| match list.spot.track {
                    Track::Song(id) => Some(id),
                    _ => None,
                });
                let songs: Vec<_> = left.chain(past.top.iter().map(|it| it.song)).collect();
                let known = services(cx).songs.clone();
                known.update(cx, |known, cx| known.want(songs.into_iter(), cx));
                this.unfinished = Some(unfinished);
                this.past = Some(past);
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

    /// A playlist, or a chart, with the first of its songs.
    pub fn playlist(&mut self, id: PlaylistId, cx: &mut Context<Self>) -> Entity<Asked<Playlist>> {
        let playlist = self.playlists.entry(id).or_insert_with(|| {
            let backend = services(cx).engine.backend().clone();
            let ask = move |_: &dyn Backend| -> Answer<Playlist> {
                Box::pin(with_first_songs(backend.clone(), id))
            };
            let playlist = cx.new(|cx| Asked::fleeting(ask, cx));
            cx.observe(&playlist, |_, _, cx| cx.notify()).detach();
            playlist
        });
        playlist.clone()
    }

    /// The first places of a chart, and whether they are still to come. The list
    /// of charts tells them of some only.
    pub fn first_places(
        &mut self,
        chart: &Chart,
        cx: &mut Context<Self>,
    ) -> (Vec<ChartEntry>, bool) {
        if !chart.top.is_empty() {
            return (chart.top.clone(), false);
        }
        let whole = self.playlist(chart.id, cx);
        let load = whole.read(cx).load();
        let entries = load.value().into_iter().flat_map(ranked);
        let entries = entries.map(|(rank, last_rank, song)| chart_entry(rank, last_rank, song));
        let is_coming = load.value().is_none() && load.error().is_none();
        (entries.collect(), is_coming)
    }

    pub fn podcast(&mut self, id: PodcastId, cx: &mut Context<Self>) -> Entity<Asked<Podcast>> {
        let podcast = self.podcasts.entry(id).or_insert_with(|| {
            let podcast = cx.new(|cx| Asked::fleeting(move |service| service.podcast(id), cx));
            cx.observe(&podcast, |_, _, cx| cx.notify()).detach();
            podcast
        });
        podcast.clone()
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

    /// New episodes of the podcasts one subscribed to.
    pub fn updates(&mut self, cx: &mut Context<Self>) -> Entity<Asked<Page<Episode>>> {
        let updates = self.updates.get_or_insert_with(|| {
            let key = || CacheKey::other("podcast-updates");
            let updates = cx.new(|cx| Asked::new(key, |it| it.podcast_updates(None), cx));
            cx.observe(&updates, |_, _, cx| cx.notify()).detach();
            updates
        });
        updates.clone()
    }

    pub fn similar_artists(
        &mut self,
        id: ArtistId,
        cx: &mut Context<Self>,
    ) -> Entity<Asked<Vec<ArtistSummary>>> {
        let similar = self.similar.entry(id).or_insert_with(|| {
            let similar = cx.new(|cx| Asked::fleeting(move |it| it.similar_artists(id), cx));
            cx.observe(&similar, |_, _, cx| cx.notify()).detach();
            similar
        });
        similar.clone()
    }

    /// Songs like another one. The service has five of them.
    pub fn similar_songs(
        &mut self,
        id: SongId,
        cx: &mut Context<Self>,
    ) -> Entity<Asked<Vec<Song>>> {
        let similar = self.songs_like.entry(id).or_insert_with(|| {
            let similar = cx.new(|cx| Asked::fleeting(move |it| it.similar_songs(id), cx));
            cx.observe(&similar, |_, _, cx| cx.notify()).detach();
            similar
        });
        similar.clone()
    }

    /// Kinds of music there are playlists of, one of each group in turn.
    pub fn tags(&mut self, cx: &mut Context<Self>) -> Entity<Asked<Vec<Arc<str>>>> {
        let tags = self.tags.get_or_insert_with(|| {
            let ask = |it: &dyn lapis_model::Backend| -> lapis_model::Answer<Vec<Arc<str>>> {
                let groups = it.playlist_tags();
                Box::pin(async move { Ok(in_turn(&groups.await?)) })
            };
            let tags = cx.new(|cx| Asked::fleeting(ask, cx));
            cx.observe(&tags, |_, _, cx| cx.notify()).detach();
            tags
        });
        tags.clone()
    }

    /// Playlists of one kind of music.
    pub fn tagged(
        &mut self,
        tag: Arc<str>,
        cx: &mut Context<Self>,
    ) -> Entity<Asked<Vec<PlaylistSummary>>> {
        let asked = tag.clone();
        let tagged = self.tagged.entry(tag).or_insert_with(|| {
            let ask = move |it: &dyn lapis_model::Backend| it.tagged_playlists(asked.clone());
            let tagged = cx.new(|cx| Asked::fleeting(ask, cx));
            cx.observe(&tagged, |_, _, cx| cx.notify()).detach();
            tagged
        });
        tagged.clone()
    }

    // As far as they are there.

    /// A playlist somebody asked for before.
    pub fn playlist_now<'a>(&self, id: PlaylistId, cx: &'a App) -> Option<&'a Playlist> {
        self.playlists.get(&id)?.read(cx).value()
    }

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

    /// The episodes that are suggested.
    pub fn picks(&self, cx: &App) -> Vec<Episode> {
        match self.content(HomeKind::EpisodePicks, cx) {
            Some(HomeSection {
                content: HomeContent::Episodes(episodes),
                ..
            }) => episodes,
            _ => Vec::new(),
        }
    }

    pub fn groups(&self, cx: &App) -> Vec<ChartGroup> {
        let charts = self.charts.as_ref();
        let groups = charts.and_then(|charts| charts.read(cx).value().cloned());
        groups.unwrap_or_default()
    }

    /// All charts. The ones the service tells the first places of are its main
    /// ones, and come first.
    pub fn ordered_charts(&self, cx: &App) -> Vec<Chart> {
        let groups = self.groups(cx);
        let mut charts: Vec<_> = groups.into_iter().flat_map(|group| group.charts).collect();
        charts.sort_by_key(|chart| chart.top.is_empty());
        charts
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
        self.ask_another(kind, false, cx);
    }

    /// The same, but what is there goes at once.
    pub fn renew(&mut self, kind: HomeKind, cx: &mut Context<Self>) {
        self.ask_another(kind, true, cx);
    }

    fn ask_another(&mut self, kind: HomeKind, clears: bool, cx: &mut Context<Self>) {
        let section = self.section(kind, cx);
        let before = section.read(cx).value().cloned();
        section.update(cx, |section, cx| {
            if clears {
                section.renew(cx);
            } else {
                section.again(cx);
            }
        });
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

fn in_turn(groups: &[TagGroup]) -> Vec<Arc<str>> {
    let most = groups.iter().map(|group| group.tags.len()).max();
    let turns = 0..most.unwrap_or(0);
    let all = turns.flat_map(|at| groups.iter().filter_map(move |group| group.tags.get(at)));
    all.take(12).cloned().collect()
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
