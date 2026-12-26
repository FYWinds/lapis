//! The data of the home pages. All variants share the same responses, so
//! switching between them does not repeat any requests.

use std::collections::HashMap;
use std::hash::Hash;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, AppContext as _, Context, Entity, Subscription, Task};
use jiff::civil::Date;
use lapis_files::Watch;
use lapis_model::{
    Album, AlbumId, AlbumSummary, Answer, ArtistId, ArtistSummary, Backend, Chart, ChartEntry,
    ChartGroup, DailySong, Episode, EpisodeOrder, Error, Feature, HomeContent, HomeKind,
    HomeSection, LastRank, Load, Page, Playlist, PlaylistCard, PlaylistId, PlaylistSummary,
    Podcast, PodcastId, Result, Song, SongId, StyleDaily, TagGroup, Track,
};
use lapis_store::{CacheKey, ListProgress, SongPlays, UnfinishedEpisode};
use lapis_ui::{Toast, toast};

use crate::data::artists;
use crate::data::asked::{Asked, DAY, HOUR};
use crate::data::charts::{self, Charts};
use crate::data::days;
use crate::pages::files;
use crate::pages::part::{Retry, Stand};
use crate::seams;
use crate::services::services;
use crate::text::common;
use crate::things::song_actions::Pick;
use crate::things::song_rows::Group;

type Section = Entity<Asked<Option<HomeSection>>>;

/// Days of listening history to load: two weeks, which are compared.
pub const DAYS: usize = 14;

/// How many songs of a playlist are requested with it. No page shows more.
const FIRST: usize = 30;

/// Listening history recorded on this machine.
#[derive(Default)]
pub struct Past {
    pub lists: Vec<ListProgress>,
    /// Listening time per day, with today last.
    pub days: [Duration; DAYS],
    /// The most played songs of the last seven days.
    pub top: Vec<SongPlays>,
}

#[derive(Default)]
pub struct HomeData {
    sections: HashMap<HomeKind, Section>,
    charts: Option<Entity<Asked<Vec<ChartGroup>>>>,
    daily: Option<Entity<Asked<Vec<DailySong>>>>,
    past_days: Option<Entity<Asked<Vec<Date>>>>,
    past_daily: HashMap<Date, Entity<Asked<Vec<DailySong>>>>,
    style_daily: Option<Entity<Asked<StyleDaily>>>,
    albums: HashMap<AlbumId, Entity<Asked<Album>>>,
    playlists: HashMap<PlaylistId, Entity<Asked<Playlist>>>,
    podcasts: HashMap<PodcastId, Entity<Asked<Podcast>>>,
    episodes: HashMap<PodcastId, Entity<Asked<Page<Episode>>>>,
    /// Unfinished episodes, latest first. `None` until they are loaded.
    pub unfinished: Option<Vec<UnfinishedEpisode>>,
    /// The rest of the local listening history.
    pub past: Option<Past>,
    updates: Option<Entity<Asked<Page<Episode>>>>,
    similar: HashMap<ArtistId, Entity<Asked<Vec<ArtistSummary>>>>,
    tagged: HashMap<Arc<str>, Entity<Asked<Vec<PlaylistSummary>>>>,
    songs_like: HashMap<SongId, Entity<Asked<Vec<Song>>>>,
    tags: Option<Entity<Asked<Vec<TagGroup>>>>,
    /// Songs on this machine. Only rebuilt when the files change: a music
    /// library can have ten thousand songs, and the pages are drawn often.
    downloads: Rc<[Pick]>,
    files: Rc<[Pick]>,
    following: Vec<Task<()>>,
    /// Subscriptions waiting for another batch.
    another: HashMap<HomeKind, Subscription>,
    /// Retry callbacks, one per request. Each only acts if its request failed.
    again: Vec<Retry>,
}

/// Fixed data for the home pages, used without sending requests. Anything
/// missing here stays in the loading state.
#[derive(Default)]
pub struct Given {
    /// Every section, including those the service has no content for.
    pub sections: Vec<(HomeKind, Option<HomeSection>)>,
    pub charts: Vec<ChartGroup>,
    pub daily: Vec<DailySong>,
    pub albums: Vec<Album>,
    pub playlists: Vec<Playlist>,
    pub updates: Vec<Episode>,
    pub unfinished: Vec<UnfinishedEpisode>,
    pub past: Past,
}

/// Load state of a section. The value is `None` if the service has no content
/// for it.
pub fn section(
    data: &Entity<HomeData>,
    kind: HomeKind,
    cx: &mut App,
) -> Stand<Option<HomeSection>> {
    let section = data.update(cx, |data, cx| data.section(kind, cx));
    Stand::of(&section, cx)
}

/// Starts a request for data that the pages show.
fn ask<T: Clone + Send + 'static>(
    make: impl FnOnce(&mut Context<Asked<T>>) -> Asked<T>,
    again: &mut Vec<Retry>,
    cx: &mut Context<HomeData>,
) -> Entity<Asked<T>> {
    let asked = cx.new(make);
    follow(&asked, again, cx);
    asked
}

/// Redraws the pages when the request changes, and registers it for
/// [`HomeData::retry`].
fn follow<T: Clone + Send + 'static>(
    asked: &Entity<Asked<T>>,
    again: &mut Vec<Retry>,
    cx: &mut Context<HomeData>,
) {
    cx.observe(asked, |_, _, cx| cx.notify()).detach();
    let failed = asked.clone();
    again.push(Rc::new(move |cx| {
        if failed.read(cx).load().error().is_some() {
            failed.update(cx, |asked, cx| asked.again(cx));
        }
    }));
}

/// The service returns playlists of other users without any songs.
async fn with_first_songs(backend: Arc<dyn Backend>, id: PlaylistId) -> Result<Playlist> {
    let mut playlist = backend.playlist(id).await?;
    if playlist.songs.is_empty() && !playlist.entries.is_empty() {
        let first = playlist.entries.iter().take(FIRST);
        let ids = first.map(|entry| entry.song).collect();
        playlist.songs = backend.songs(ids).await?;
    }
    Ok(playlist)
}

/// Returns the known songs with their current and previous rank. Songs that the
/// service no longer has are skipped, which leaves a gap in the ranks.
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
        let engine = &services(cx).engine;
        let (downloads, files) = (engine.downloads().watch(), engine.local().watch());
        this.follow(downloads, Self::look_at_downloads, cx);
        this.follow(files, Self::look_at_files, cx);
        this
    }

    pub fn given(given: Given, cx: &mut Context<Self>) -> Self {
        fn all<K: Eq + Hash, T: Clone + Send + 'static>(
            given: impl IntoIterator<Item = (K, T)>,
            cx: &mut App,
        ) -> HashMap<K, Entity<Asked<T>>> {
            let given = given.into_iter();
            let asked = given.map(|(key, value)| (key, cx.new(|_| Asked::given(value))));
            asked.collect()
        }
        let albums = given.albums.into_iter();
        let playlists = given.playlists.into_iter();
        let updates = Page {
            items: given.updates,
            total: None,
            next: None,
        };
        Self {
            sections: all(given.sections, cx),
            charts: Some(cx.new(|_| Asked::given(given.charts))),
            daily: Some(cx.new(|_| Asked::given(given.daily))),
            albums: all(albums.map(|it| (it.summary.id, it)), cx),
            playlists: all(playlists.map(|it| (it.summary.id, it)), cx),
            updates: Some(cx.new(|_| Asked::given(updates))),
            unfinished: Some(given.unfinished),
            past: Some(given.past),
            ..Self::default()
        }
    }

    fn follow(
        &mut self,
        mut changes: Watch,
        look: fn(&mut Self, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) {
        look(self, cx);
        self.following.push(cx.spawn(async move |this, cx| {
            while changes.changed().await && this.update(cx, look).is_ok() {}
        }));
    }

    fn look_at_downloads(&mut self, cx: &mut Context<Self>) {
        let state = services(cx).engine.downloads().state();
        let songs = state.files().iter().filter_map(|file| match &*file.item {
            lapis_files::Item::Song(song) => Some(Arc::new(song.clone())),
            _ => None,
        });
        self.downloads = Group::new(songs, files::downloads_source()).picks;
        cx.notify();
    }

    fn look_at_files(&mut self, cx: &mut Context<Self>) {
        let state = services(cx).engine.local().state();
        let source = files::local_source();
        self.files = Group::of_files(state.songs.all(), source).picks;
        cx.notify();
    }

    /// Downloaded songs, latest first.
    pub fn downloads(&self) -> Group {
        Group {
            picks: self.downloads.clone(),
            source: files::downloads_source(),
        }
    }

    /// The local music library.
    pub fn files(&self) -> Group {
        Group {
            picks: self.files.clone(),
            source: files::local_source(),
        }
    }

    /// Reloads the listening history and the unfinished episodes. The style of the
    /// daily songs may have been changed as well.
    pub fn look_back(&mut self, cx: &mut Context<Self>) {
        if let Some(daily) = &self.style_daily {
            daily.update(cx, |daily, cx| daily.again(cx));
        }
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
            let is_empty = past.lists.is_empty() && past.top.is_empty();
            let _ = this.update(cx, |this, cx| {
                let made_up = is_empty.then(|| seams::past(cx)).flatten();
                let (past, unfinished) = made_up.unwrap_or((past, unfinished));
                // The pages need the durations and titles of these songs.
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

    // Requests. Each one is sent only once.

    pub fn section(&mut self, kind: HomeKind, cx: &mut Context<Self>) -> Section {
        let make = |cx: &mut Context<_>| {
            let key = move || CacheKey::home(kind);
            Asked::lasting(HOUR, key, move |service| service.home_section(kind), cx)
        };
        let section = self.sections.entry(kind);
        section
            .or_insert_with(|| ask(make, &mut self.again, cx))
            .clone()
    }

    pub fn charts(&mut self, cx: &mut Context<Self>) -> Entity<Asked<Vec<ChartGroup>>> {
        let charts = self.charts.get_or_insert_with(|| {
            let charts = services(cx).charts.clone().update(cx, Charts::ask);
            follow(&charts, &mut self.again, cx);
            charts
        });
        charts.clone()
    }

    pub fn daily(&mut self, cx: &mut Context<Self>) -> Entity<Asked<Vec<DailySong>>> {
        let daily = &mut self.daily;
        daily
            .get_or_insert_with(|| ask(days::songs, &mut self.again, cx))
            .clone()
    }

    /// Only for members.
    pub fn past_days(&mut self, cx: &mut Context<Self>) -> Entity<Asked<Vec<Date>>> {
        let days = &mut self.past_days;
        days.get_or_insert_with(|| ask(days::past_days, &mut self.again, cx))
            .clone()
    }

    pub fn past_daily(
        &mut self,
        day: Date,
        cx: &mut Context<Self>,
    ) -> Entity<Asked<Vec<DailySong>>> {
        let songs = self.past_daily.entry(day);
        songs
            .or_insert_with(|| ask(|cx| days::past(day, cx), &mut self.again, cx))
            .clone()
    }

    pub fn style_daily(&mut self, cx: &mut Context<Self>) -> Entity<Asked<StyleDaily>> {
        let daily = &mut self.style_daily;
        daily
            .get_or_insert_with(|| ask(days::in_style, &mut self.again, cx))
            .clone()
    }

    pub fn album(&mut self, id: AlbumId, cx: &mut Context<Self>) -> Entity<Asked<Album>> {
        let make = |cx: &mut Context<_>| {
            let key = move || CacheKey::album(id);
            Asked::lasting(HOUR, key, move |service| service.album(id), cx)
        };
        let album = self.albums.entry(id);
        album
            .or_insert_with(|| ask(make, &mut self.again, cx))
            .clone()
    }

    /// A playlist or chart with its first songs.
    pub fn playlist(&mut self, id: PlaylistId, cx: &mut Context<Self>) -> Entity<Asked<Playlist>> {
        let make = |cx: &mut Context<_>| {
            let ask = move |it: &Arc<dyn Backend>| -> Answer<Playlist> {
                Box::pin(with_first_songs(it.clone(), id))
            };
            Asked::first_songs(id, FIRST, ask, cx)
        };
        let playlist = self.playlists.entry(id);
        playlist
            .or_insert_with(|| ask(make, &mut self.again, cx))
            .clone()
    }

    /// The top entries of a chart, and whether they are still loading. The list
    /// of charts only includes them for some charts.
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
        let entries = load.value().map(Self::places).unwrap_or_default();
        let is_coming = load.value().is_none() && load.error().is_none();
        (entries, is_coming)
    }

    /// The entries of a chart whose songs are loaded.
    pub fn places(chart: &Playlist) -> Vec<ChartEntry> {
        let entries = ranked(chart);
        let entries = entries.map(|(rank, last_rank, song)| chart_entry(rank, last_rank, song));
        entries.collect()
    }

    pub fn podcast(&mut self, id: PodcastId, cx: &mut Context<Self>) -> Entity<Asked<Podcast>> {
        let make = |cx: &mut Context<_>| {
            let key = move || CacheKey::podcast(id);
            Asked::lasting(DAY, key, move |it| it.podcast(id), cx)
        };
        let podcast = self.podcasts.entry(id);
        podcast
            .or_insert_with(|| ask(make, &mut self.again, cx))
            .clone()
    }

    pub fn episodes(
        &mut self,
        id: PodcastId,
        cx: &mut Context<Self>,
    ) -> Entity<Asked<Page<Episode>>> {
        let make = |cx: &mut Context<_>| {
            let key = move || CacheKey::podcast_episodes(id);
            let latest = EpisodeOrder::Latest;
            Asked::lasting(
                HOUR,
                key,
                move |it| it.podcast_episodes(id, latest, None),
                cx,
            )
        };
        let episodes = self.episodes.entry(id);
        episodes
            .or_insert_with(|| ask(make, &mut self.again, cx))
            .clone()
    }

    /// New episodes of the subscribed podcasts.
    pub fn updates(&mut self, cx: &mut Context<Self>) -> Entity<Asked<Page<Episode>>> {
        let make = |cx: &mut Context<_>| {
            Asked::new(CacheKey::podcast_updates, |it| it.podcast_updates(None), cx)
        };
        let updates = &mut self.updates;
        updates
            .get_or_insert_with(|| ask(make, &mut self.again, cx))
            .clone()
    }

    pub fn similar_artists(
        &mut self,
        id: ArtistId,
        cx: &mut Context<Self>,
    ) -> Entity<Asked<Vec<ArtistSummary>>> {
        let make = |cx: &mut Context<_>| artists::similar(id, cx);
        let similar = self.similar.entry(id);
        similar
            .or_insert_with(|| ask(make, &mut self.again, cx))
            .clone()
    }

    /// Songs similar to another one. The service returns five.
    pub fn similar_songs(
        &mut self,
        id: SongId,
        cx: &mut Context<Self>,
    ) -> Entity<Asked<Vec<Song>>> {
        let make = |cx: &mut Context<_>| {
            let key = move || CacheKey::similar_songs(id);
            Asked::lasting(DAY, key, move |it| it.similar_songs(id), cx)
        };
        let similar = self.songs_like.entry(id);
        similar
            .or_insert_with(|| ask(make, &mut self.again, cx))
            .clone()
    }

    /// Music categories that have playlists; see [`in_turn`].
    pub fn tags(&mut self, cx: &mut Context<Self>) -> Entity<Asked<Vec<TagGroup>>> {
        let make = |cx: &mut Context<_>| {
            Asked::lasting(DAY, CacheKey::playlist_tags, |it| it.playlist_tags(), cx)
        };
        let tags = &mut self.tags;
        tags.get_or_insert_with(|| ask(make, &mut self.again, cx))
            .clone()
    }

    /// Playlists of one music category.
    pub fn tagged(
        &mut self,
        tag: Arc<str>,
        cx: &mut Context<Self>,
    ) -> Entity<Asked<Vec<PlaylistSummary>>> {
        let asked = tag.clone();
        let make = |cx: &mut Context<_>| {
            let kept_as = asked.clone();
            let key = move || CacheKey::tagged_playlists(&kept_as);
            Asked::lasting(DAY, key, move |it| it.tagged_playlists(asked.clone()), cx)
        };
        let tagged = self.tagged.entry(tag);
        tagged
            .or_insert_with(|| ask(make, &mut self.again, cx))
            .clone()
    }

    /// Repeats all requests that failed.
    pub fn retry(&self, cx: &mut Context<Self>) {
        for again in &self.again {
            again(cx);
        }
    }

    // Data that is already loaded.

    /// Returns a playlist if it was requested before and has loaded.
    pub fn playlist_now<'a>(&self, id: PlaylistId, cx: &'a App) -> Option<&'a Playlist> {
        self.playlists.get(&id)?.read(cx).value()
    }

    fn content<'a>(&self, kind: HomeKind, cx: &'a App) -> Option<&'a HomeContent> {
        let section = self.sections.get(&kind)?.read(cx).value()?;
        section.as_ref().map(|section| &section.content)
    }

    pub fn features<'a>(&self, cx: &'a App) -> &'a [Feature] {
        match self.content(HomeKind::Today, cx) {
            Some(HomeContent::Features(features)) => features,
            _ => &[],
        }
    }

    pub fn cards<'a>(&self, cx: &'a App) -> &'a [PlaylistCard] {
        match self.content(HomeKind::Playlists, cx) {
            Some(HomeContent::Playlists(cards)) => cards,
            _ => &[],
        }
    }

    pub fn new_albums<'a>(&self, cx: &'a App) -> &'a [AlbumSummary] {
        match self.content(HomeKind::NewReleases, cx) {
            Some(HomeContent::Releases { albums, .. }) => albums,
            _ => &[],
        }
    }

    /// Recommended episodes.
    pub fn picks<'a>(&self, cx: &'a App) -> &'a [Episode] {
        match self.content(HomeKind::EpisodePicks, cx) {
            Some(HomeContent::Episodes(episodes)) => episodes,
            _ => &[],
        }
    }

    /// All charts, in the order used by the service.
    pub fn all_charts<'a>(&self, cx: &'a App) -> impl Iterator<Item = &'a Chart> + use<'a> {
        let groups = self.charts.as_ref().and_then(|it| it.read(cx).value());
        charts::all(groups.map_or(&[], Vec::as_slice))
    }

    /// All charts, starting with the main ones: those that the service returns
    /// with their top entries.
    pub fn ordered_charts<'a>(&self, cx: &'a App) -> Vec<&'a Chart> {
        let mut charts: Vec<_> = self.all_charts(cx).collect();
        charts.sort_by_key(|chart| chart.top.is_empty());
        charts
    }

    /// Combined load state of `kinds`, the daily songs and the charts, as far
    /// as they were requested.
    pub fn progress(&self, kinds: &[HomeKind], cx: &App) -> Progress {
        let mut progress = Progress::default();
        for section in kinds.iter().filter_map(|kind| self.sections.get(kind)) {
            progress.count(section.read(cx).load(), Option::is_some);
        }
        if let Some(daily) = &self.daily {
            progress.count(daily.read(cx).load(), |songs| !songs.is_empty());
        }
        if let Some(charts) = &self.charts {
            progress.count(charts.read(cx).load(), |groups| !groups.is_empty());
        }
        progress
    }

    pub fn awaits_another(&self, kind: HomeKind) -> bool {
        self.another.contains_key(&kind)
    }

    /// Requests another batch and shows a toast if nothing new comes back.
    pub fn another(&mut self, kind: HomeKind, cx: &mut Context<Self>) {
        self.ask_another(kind, false, cx);
    }

    /// Same as [`Self::another`], but clears the current content immediately.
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
            move |this, section, _: &crate::data::asked::Answered, cx| {
                this.another.remove(&kind);
                cx.notify();
                let section = section.read(cx);
                if section.load().error().is_none() && section.value() == before.as_ref() {
                    toast(cx, Toast::new(common::no_more()));
                }
            },
        );
        self.another.insert(kind, waiting);
    }
}

/// Returns up to 12 tags, taking one from each group in turn.
pub fn in_turn(groups: &[TagGroup]) -> Vec<Arc<str>> {
    let most = groups.iter().map(|group| group.tags.len()).max();
    let turns = 0..most.unwrap_or(0);
    let all = turns.flat_map(|at| groups.iter().filter_map(move |group| group.tags.get(at)));
    all.take(12).cloned().collect()
}

#[derive(Default)]
pub struct Progress {
    /// At least one response has content.
    pub has_some: bool,
    /// At least one request is still pending.
    pub is_waiting: bool,
    pub error: Option<Error>,
}

impl Progress {
    fn count<T>(&mut self, load: &Load<T>, has: impl FnOnce(&T) -> bool) {
        match (load.value(), load.error()) {
            (Some(value), _) => self.has_some |= has(value),
            (None, None) => self.is_waiting = true,
            (None, Some(error)) => {
                self.error.get_or_insert_with(|| error.clone());
            }
        }
    }
}
