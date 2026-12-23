//! What the home pages are made of. All of them are put together from the same
//! answers, so changing between them asks for nothing twice.

use std::collections::HashMap;
use std::hash::Hash;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, AppContext as _, Context, Entity, Subscription, Task};
use lapis_files::Watch;
use lapis_model::{
    Album, AlbumId, AlbumSummary, Answer, ArtistId, ArtistSummary, Backend, Chart, ChartEntry,
    ChartGroup, DailySong, Episode, EpisodeOrder, Error, Feature, HomeContent, HomeKind,
    HomeSection, LastRank, Load, Page, Playlist, PlaylistCard, PlaylistId, PlaylistSummary,
    Podcast, PodcastId, Result, Song, SongId, TagGroup, Track,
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
    tags: Option<Entity<Asked<Vec<TagGroup>>>>,
    /// What is on this machine. It is put together when that changes: a music
    /// library can have ten thousand songs, and the pages are drawn often.
    downloads: Rc<[Pick]>,
    files: Rc<[Pick]>,
    following: Vec<Task<()>>,
    /// Waits for another batch.
    another: HashMap<HomeKind, Subscription>,
    /// Each asks again for one of all these, if that could not be had.
    again: Vec<Retry>,
}

/// What the pages are made of where nobody is asked for it. What is not in here
/// is on its way for good.
#[derive(Default)]
pub struct Given {
    /// Each of them, also those the service has nothing for.
    pub sections: Vec<(HomeKind, Option<HomeSection>)>,
    pub charts: Vec<ChartGroup>,
    pub daily: Vec<DailySong>,
    pub albums: Vec<Album>,
    pub playlists: Vec<Playlist>,
    pub updates: Vec<Episode>,
    pub unfinished: Vec<UnfinishedEpisode>,
    pub past: Past,
}

/// How one of the sections of the service stands, which may have nothing for it.
pub fn section(
    data: &Entity<HomeData>,
    kind: HomeKind,
    cx: &mut App,
) -> Stand<Option<HomeSection>> {
    let section = data.update(cx, |data, cx| data.section(kind, cx));
    Stand::of(&section, cx)
}

/// Asks for something the pages are drawn from.
fn ask<T: Clone + Send + 'static>(
    make: impl FnOnce(&mut Context<Asked<T>>) -> Asked<T>,
    again: &mut Vec<Retry>,
    cx: &mut Context<HomeData>,
) -> Entity<Asked<T>> {
    let asked = cx.new(make);
    follow(&asked, again, cx);
    asked
}

/// The pages are drawn anew with what comes of it, and it is asked for once
/// more with everything that failed.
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

    /// Songs that were downloaded, the latest first.
    pub fn downloads(&self) -> Group {
        Group {
            picks: self.downloads.clone(),
            source: files::downloads_source(),
        }
    }

    /// The music library.
    pub fn files(&self) -> Group {
        Group {
            picks: self.files.clone(),
            source: files::local_source(),
        }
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
            let is_empty = past.lists.is_empty() && past.top.is_empty();
            let _ = this.update(cx, |this, cx| {
                let made_up = is_empty.then(|| seams::past(cx)).flatten();
                let (past, unfinished) = made_up.unwrap_or((past, unfinished));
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

    // What can be asked for. Each is asked for once.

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

    /// A playlist, or a chart, with the first of its songs.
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
        let entries = load.value().map(Self::places).unwrap_or_default();
        let is_coming = load.value().is_none() && load.error().is_none();
        (entries, is_coming)
    }

    /// The places of a chart with as many of its songs as are there.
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

    /// New episodes of the podcasts one subscribed to.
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

    /// Songs like another one. The service has five of them.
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

    /// Kinds of music there are playlists of; see [`in_turn`].
    pub fn tags(&mut self, cx: &mut Context<Self>) -> Entity<Asked<Vec<TagGroup>>> {
        let make = |cx: &mut Context<_>| {
            Asked::lasting(DAY, CacheKey::playlist_tags, |it| it.playlist_tags(), cx)
        };
        let tags = &mut self.tags;
        tags.get_or_insert_with(|| ask(make, &mut self.again, cx))
            .clone()
    }

    /// Playlists of one kind of music.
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

    /// Asks again for everything that could not be had.
    pub fn retry(&self, cx: &mut Context<Self>) {
        for again in &self.again {
            again(cx);
        }
    }

    // As far as they are there.

    /// A playlist somebody asked for before.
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

    /// The episodes that are suggested.
    pub fn picks<'a>(&self, cx: &'a App) -> &'a [Episode] {
        match self.content(HomeKind::EpisodePicks, cx) {
            Some(HomeContent::Episodes(episodes)) => episodes,
            _ => &[],
        }
    }

    /// All charts, in the order of the service.
    pub fn all_charts<'a>(&self, cx: &'a App) -> impl Iterator<Item = &'a Chart> + use<'a> {
        let groups = self.charts.as_ref().and_then(|it| it.read(cx).value());
        charts::all(groups.map_or(&[], Vec::as_slice))
    }

    /// The same, but its main ones come first: those the service tells the first
    /// places of.
    pub fn ordered_charts<'a>(&self, cx: &'a App) -> Vec<&'a Chart> {
        let mut charts: Vec<_> = self.all_charts(cx).collect();
        charts.sort_by_key(|chart| chart.top.is_empty());
        charts
    }

    /// How asking for some of it went so far.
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

/// The first of them, one of each group in turn.
pub fn in_turn(groups: &[TagGroup]) -> Vec<Arc<str>> {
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
