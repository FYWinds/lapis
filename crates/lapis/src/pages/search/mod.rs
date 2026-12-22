//! What a search found: a little of everything, and every kind for itself. One
//! page serves all words, so that searching for others changes only what is
//! found: the old results wait, dimmed, until the new ones are there. What was
//! found before is kept to come back to.

mod best;
mod episodes;

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, Global, IntoElement, Pixels, Render,
    SharedString, Task, WeakEntity, Window, div, prelude::*, px,
};
use gpui_base::transition;
use lapis_model::{
    AlbumSummary, ArtistSummary, Episode, Excerpt, HotSearch, Load, LyricMatch, Origin, Person,
    Phase, PlaylistSummary, PodcastFee, PodcastSummary, Scene, SearchKind, SearchOverview, Song,
    UserId,
};
use lapis_player::queue::{Candidate, Source};
use lapis_ui::format::{length, thousands};
use lapis_ui::{
    ActiveTheme, Button, Card, CardGrid, CardShape, Chip, ComponentMeta, ComponentUse, IconName,
    Message, PageFrame, PageScroll, Section, Shelf, Tabs, TrackColumn, TrackRow, TrackTable,
    component_meta, metrics, motion, page_width,
};

pub use self::episodes::Episodes;
use super::common;
use super::pieces::{self, Pieces};
use crate::episodes as podcast_episodes;
use crate::listened::is_playing;
use crate::navigator::{self, Headline, Navigator, Page};
use crate::playback::Turned;
use crate::route::Route;
use crate::search::{self, Term, hits};
use crate::services::services;
use crate::song_list::{Entry, ListSpec, SongList};
use crate::{cards, collection::Collected, network, people};

static META: ComponentMeta = component_meta!("SearchPage");

/// From this width on the best match is beside the songs.
const BESIDE: f32 = 800.;
/// Below this the tabs stand closer.
const NARROW: f32 = 640.;
/// This close to the end of a list more of it is asked for.
const NEAR_END: f32 = 200.;
/// How many cards a shelf has, and how many of what is listed in rows.
const SHELF: usize = 10;
const ROWS: usize = 6;
const SONGS: usize = 5;
/// Words to try instead.
const TRY: usize = 5;
const STALE: f32 = 0.4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    All,
    Songs,
    Playlists,
    Albums,
    Artists,
    Podcasts,
    Episodes,
    Lyrics,
    Users,
}

const TABS: [(Tab, &str, &str); 9] = [
    (Tab::All, "综合", ""),
    (Tab::Songs, "歌曲", "首"),
    (Tab::Playlists, "歌单", "个"),
    (Tab::Albums, "专辑", "张"),
    (Tab::Artists, "歌手", "位"),
    (Tab::Podcasts, "播客", "个"),
    (Tab::Episodes, "节目", "期"),
    (Tab::Lyrics, "歌词", "首"),
    (Tab::Users, "用户", "位"),
];

impl Tab {
    fn place(self) -> usize {
        TABS.iter().position(|(tab, ..)| *tab == self).unwrap_or(0)
    }

    fn of(kind: SearchKind) -> Self {
        match kind {
            SearchKind::Songs => Self::Songs,
            SearchKind::Playlists => Self::Playlists,
            SearchKind::Albums => Self::Albums,
            SearchKind::Artists => Self::Artists,
            SearchKind::Podcasts => Self::Podcasts,
            SearchKind::Episodes => Self::Episodes,
            SearchKind::Users => Self::Users,
        }
    }

    fn total(self, all: &SearchOverview) -> Option<u32> {
        match self {
            Self::All | Self::Lyrics => None,
            Self::Songs => all.songs.total,
            Self::Playlists => all.playlists.total,
            Self::Albums => all.albums.total,
            Self::Artists => all.artists.total,
            Self::Podcasts => all.podcasts.total,
            Self::Episodes => all.episodes.total,
            Self::Users => all.users.total,
        }
    }
}

/// A list with rows, once there is something in it.
#[derive(Default)]
struct Listed {
    list: Option<Entity<SongList>>,
    count: usize,
}

/// Everything that is known about one search.
struct Found {
    overview: Load<Arc<SearchOverview>>,
    first_songs: Option<Entity<SongList>>,
    songs: Entity<Pieces<Song>>,
    song_list: Listed,
    lyrics: Entity<Pieces<LyricMatch>>,
    lyric_list: Listed,
    episodes: Entity<Pieces<Episode>>,
    episode_list: Listed,
    episode_kind: Episodes,
    playlists: Entity<Pieces<PlaylistSummary>>,
    albums: Entity<Pieces<AlbumSummary>>,
    artists: Entity<Pieces<ArtistSummary>>,
    podcasts: Entity<Pieces<PodcastSummary>>,
    users: Entity<Pieces<Person>>,
    /// Where one was when one left it.
    left_at: Option<(Tab, Pixels)>,
    /// Which of the first songs is to be played as soon as there are more to
    /// go on with.
    starts: Option<usize>,
    asking: Task<()>,
}

/// Runs the same for the pieces of a tab, whatever they are.
macro_rules! with_pieces {
    ($found:expr, $tab:expr, $pieces:ident => $then:expr) => {
        match $tab {
            Tab::All => None,
            Tab::Songs => Some({
                let $pieces = &$found.songs;
                $then
            }),
            Tab::Playlists => Some({
                let $pieces = &$found.playlists;
                $then
            }),
            Tab::Albums => Some({
                let $pieces = &$found.albums;
                $then
            }),
            Tab::Artists => Some({
                let $pieces = &$found.artists;
                $then
            }),
            Tab::Podcasts => Some({
                let $pieces = &$found.podcasts;
                $then
            }),
            Tab::Episodes => Some({
                let $pieces = &$found.episodes;
                $then
            }),
            Tab::Lyrics => Some({
                let $pieces = &$found.lyrics;
                $then
            }),
            Tab::Users => Some({
                let $pieces = &$found.users;
                $then
            }),
        }
    };
}

pub struct SearchPage {
    /// What was asked for last.
    term: Term,
    /// Whose results are drawn.
    shown: Term,
    found: HashMap<Term, Found>,
    tab: Tab,
    turned: Option<Instant>,
    hot: Load<Vec<HotSearch>>,
    user: Option<UserId>,
    shows_playing: bool,
    scroll: PageScroll,
    asking: Task<()>,
}

struct Open(WeakEntity<SearchPage>);

impl Global for Open {}

/// The page for all words, which may be there already.
pub fn open(term: Term, cx: &mut App) -> Entity<SearchPage> {
    let user = me(cx);
    let open = cx.try_global::<Open>().and_then(|open| open.0.upgrade());
    if let Some(page) = open.filter(|page| page.read(cx).user == user) {
        return page;
    }
    let page = cx.new(|cx| SearchPage::new(term, user, cx));
    cx.set_global(Open(page.downgrade()));
    let follows = page.downgrade();
    // It may be the first page, before there is anything to go between pages.
    cx.defer(move |cx| {
        if let Some((page, navigator)) = follows.upgrade().zip(navigator::installed(cx)) {
            page.update(cx, |_, cx| {
                cx.observe(&navigator, SearchPage::turn).detach();
            });
        }
    });
    page
}

fn me(cx: &App) -> Option<UserId> {
    let library = services(cx).library.read(cx);
    library.user().map(|account| account.user.id)
}

impl SearchPage {
    fn new(term: Term, user: Option<UserId>, cx: &mut Context<Self>) -> Self {
        let (playback, collection, library) = {
            let services = services(cx);
            (
                services.playback.clone(),
                services.collection.clone(),
                services.library.clone(),
            )
        };
        cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify())
            .detach();
        cx.observe(&collection, |_, _, cx| cx.notify()).detach();
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        let mut this = Self {
            term,
            shown: term,
            found: HashMap::new(),
            tab: Tab::All,
            turned: None,
            hot: Load::default(),
            user,
            shows_playing: false,
            scroll: PageScroll::new(),
            asking: Task::ready(()),
        };
        this.look_for(term, cx);
        this
    }

    // Going from one search to another.

    /// Another page of the history is open.
    fn turn(&mut self, navigator: Entity<Navigator>, cx: &mut Context<Self>) {
        let Route::Search(term) = navigator.read(cx).current().route else {
            return;
        };
        if term == self.term {
            return;
        }
        if self.term == self.shown {
            let left_at = (self.tab, self.scroll.offset());
            if let Some(found) = self.found.get_mut(&self.term) {
                found.left_at = Some(left_at);
            }
        }
        self.term = term;
        let is_asked_anew = search::take_asked(term);
        let back_to = self.found.get(&term).and_then(|found| found.left_at);
        if let Some((tab, offset)) = back_to.filter(|_| !is_asked_anew) {
            self.shown = term;
            self.tab = tab;
            self.turned = None;
            self.scroll.jump(offset);
        }
        self.look_for(term, cx);
    }

    fn look_for(&mut self, term: Term, cx: &mut Context<Self>) {
        if !self.found.contains_key(&term) {
            let found = self.begin(term, cx);
            self.found.insert(term, found);
        }
        self.ask(term, cx);
        self.want(self.tab, cx);
        self.settle(cx);
    }

    fn begin(&self, term: Term, cx: &mut Context<Self>) -> Found {
        let query = term.query();
        macro_rules! pieces {
            ($item:ty, $key:expr, $ask:ident) => {{
                let query = query.clone();
                let pieces = cx.new(|_| {
                    Pieces::new($key, move |from, cx| {
                        services(cx).backend().$ask(query.clone(), from)
                    })
                });
                cx.observe(&pieces, move |this: &mut Self, _, cx| this.came(term, cx))
                    .detach();
                pieces
            }};
        }
        Found {
            overview: Load::default(),
            first_songs: None,
            songs: pieces!(Song, |it: &Song| it.id.0, search_songs),
            song_list: Listed::default(),
            lyrics: pieces!(LyricMatch, |it: &LyricMatch| it.song.id.0, search_lyrics),
            lyric_list: Listed::default(),
            episodes: pieces!(Episode, |it: &Episode| it.id.0, search_episodes),
            episode_list: Listed::default(),
            episode_kind: Episodes::new(source(term)),
            playlists: pieces!(
                PlaylistSummary,
                |it: &PlaylistSummary| it.id.0,
                search_playlists
            ),
            albums: pieces!(AlbumSummary, |it: &AlbumSummary| it.id.0, search_albums),
            artists: pieces!(ArtistSummary, |it: &ArtistSummary| it.id.0, search_artists),
            podcasts: pieces!(
                PodcastSummary,
                |it: &PodcastSummary| it.id.0,
                search_podcasts
            ),
            users: pieces!(Person, |it: &Person| it.user.id.0, search_users),
            left_at: None,
            starts: None,
            asking: Task::ready(()),
        }
    }

    /// Asks for a little of everything, unless that is known.
    fn ask(&mut self, term: Term, cx: &mut Context<Self>) {
        let Some(found) = self.found.get_mut(&term) else {
            return;
        };
        if matches!(found.overview.phase(), Phase::Ready | Phase::Loading) {
            return;
        }
        found.overview.begin();
        let answer = services(cx).backend().search(term.query());
        found.asking = cx.spawn(async move |this, cx| {
            let answer = answer.await.map(Arc::new);
            let _ = this.update(cx, |this, cx| {
                network::heard(&answer, cx);
                if let Ok(overview) = &answer {
                    this.want_collected(overview, cx);
                    if overview.order.is_empty() {
                        this.ask_for_hot(cx);
                    }
                }
                if let Some(found) = this.found.get_mut(&term) {
                    found.overview.finish(answer);
                }
                this.list_first_songs(term, cx);
                this.settle(cx);
            });
        });
        cx.notify();
    }

    /// The results do not say whether the account has the best match already.
    fn want_collected(&self, overview: &SearchOverview, cx: &mut Context<Self>) {
        use lapis_model::BestMatch;
        let collection = services(cx).collection.clone();
        collection.update(cx, |it, cx| match overview.best {
            Some(BestMatch::Artist(_)) => it.want::<ArtistSummary>(cx),
            Some(BestMatch::Album(_)) => it.want::<AlbumSummary>(cx),
            Some(BestMatch::Podcast(_)) => it.want::<PodcastSummary>(cx),
            Some(BestMatch::Playlist(_)) | None => {}
        });
    }

    fn ask_for_hot(&mut self, cx: &mut Context<Self>) {
        if matches!(self.hot.phase(), Phase::Ready | Phase::Loading) {
            return;
        }
        self.hot.begin();
        let answer = services(cx).backend().hot_searches();
        self.asking = cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.hot.finish(answer);
                cx.notify();
            });
        });
    }

    /// The first of what is in a tab.
    fn want(&self, tab: Tab, cx: &mut Context<Self>) {
        if let Some(found) = self.found.get(&self.term) {
            with_pieces!(found, tab, pieces => {
                if pieces.read(cx).is_pending() {
                    pieces.clone().update(cx, |it, cx| it.more(cx));
                }
            });
        }
    }

    fn came(&mut self, term: Term, cx: &mut Context<Self>) {
        self.list_songs(term, cx);
        self.list_lyrics(term, cx);
        self.list_episodes(term, cx);
        self.start(term, cx);
        self.settle(cx);
    }

    /// Whether there is something to show for the open tab, or a reason why
    /// not.
    fn is_ready(&self, term: Term, cx: &App) -> bool {
        let Some(found) = self.found.get(&term) else {
            return false;
        };
        match found.overview.phase() {
            Phase::Failed(_) => return true,
            Phase::Ready => {}
            Phase::Idle | Phase::Loading => return false,
        }
        let is_empty = (found.overview.value()).is_some_and(|it| it.order.is_empty());
        is_empty
            || with_pieces!(found, self.tab, pieces => !pieces.read(cx).is_pending())
                .unwrap_or(true)
    }

    /// Shows the new results once there are any.
    fn settle(&mut self, cx: &mut Context<Self>) {
        if self.term != self.shown && self.is_ready(self.term, cx) {
            self.shown = self.term;
        }
        if self.shows_playing
            && let Some(found) = self.found.get(&self.shown)
            && let Some(list) = &found.song_list.list
        {
            self.shows_playing = false;
            list.read(cx).show_playing(cx);
        }
        cx.notify();
    }

    fn turn_to(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab == tab {
            return;
        }
        self.tab = tab;
        self.turned = Some(Instant::now());
        self.want(tab, cx);
        // What is on screen may be older.
        self.shown = self.term;
        self.scroll.jump(px(0.));
        cx.notify();
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        self.ask(self.term, cx);
        if let Some(found) = self.found.get(&self.term) {
            with_pieces!(found, self.tab, pieces => {
                if pieces.read(cx).error().is_some() {
                    pieces.clone().update(cx, |it, cx| it.retry(cx));
                }
            });
        }
        cx.notify();
    }

    // Lists.

    fn feed(
        listed: &mut Listed,
        entries: Vec<Entry>,
        spec: impl FnOnce() -> ListSpec,
        scroll: &PageScroll,
        cx: &mut Context<Self>,
    ) {
        if entries.len() == listed.count {
            return;
        }
        listed.count = entries.len();
        let entries: Arc<[Entry]> = entries.into();
        match &listed.list {
            Some(list) => list.update(cx, |list, cx| list.replace(entries, cx)),
            None => {
                let list = cx.new(|cx| SongList::new(entries, spec(), scroll.clone(), cx));
                cx.observe(&list, |_, _, cx| cx.notify()).detach();
                listed.list = Some(list);
            }
        }
    }

    fn list_songs(&mut self, term: Term, cx: &mut Context<Self>) {
        let Some(found) = self.found.get_mut(&term) else {
            return;
        };
        let songs = found.songs.read(cx).items.clone();
        if songs.len() == found.song_list.count {
            return;
        }
        let entries = songs
            .iter()
            .map(|song| Entry::from(Arc::new(song.clone())))
            .collect();
        let shared = services(cx).songs.clone();
        shared.update(cx, |shared, cx| shared.add(songs, cx));
        let spec = || {
            let mut spec = ListSpec::new(source(term));
            spec.columns = Rc::new(|_, _| {
                use TrackColumn::*;
                vec![Index, Cover, Title, Album, Like, Duration]
            });
            spec.sortable = false;
            spec
        };
        Self::feed(&mut found.song_list, entries, spec, &self.scroll, cx);
    }

    fn list_lyrics(&mut self, term: Term, cx: &mut Context<Self>) {
        let Some(found) = self.found.get_mut(&term) else {
            return;
        };
        let lyrics = found.lyrics.read(cx).items.clone();
        if lyrics.len() == found.lyric_list.count {
            return;
        }
        let corrected = (found.overview.value()).and_then(|it| it.corrected.as_ref());
        let words = corrected.map_or_else(|| term.words(), |it| it.words.clone());
        let entries = lyrics
            .iter()
            .map(|found| {
                let hits = hits(&found.line, &words);
                Entry {
                    line: Some((found.line.clone().into(), hits)),
                    ..Entry::from(Arc::new(found.song.clone()))
                }
            })
            .collect();
        let shared = services(cx).songs.clone();
        let songs: Vec<Song> = lyrics.into_iter().map(|found| found.song).collect();
        shared.update(cx, |shared, cx| shared.add(songs, cx));
        let spec = || {
            let mut spec = ListSpec::new(source(term));
            spec.columns = Rc::new(|_, _| {
                use TrackColumn::*;
                vec![Cover, Title, Artists, Like, Duration]
            });
            spec.sortable = false;
            spec
        };
        Self::feed(&mut found.lyric_list, entries, spec, &self.scroll, cx);
    }

    fn list_episodes(&mut self, term: Term, cx: &mut Context<Self>) {
        let Some(found) = self.found.get_mut(&term) else {
            return;
        };
        let episodes = found.episodes.read(cx).items.clone();
        if episodes.len() == found.episode_list.count {
            return;
        }
        found.episode_kind.add(&episodes);
        let entries = (episodes.iter())
            .map(|episode| podcast_episodes::entry(episode, cx))
            .collect();
        let kind = found.episode_kind.clone();
        let spec = move || {
            let mut spec = ListSpec::new(source(term));
            spec.columns = Rc::new(|_, _| {
                use TrackColumn::*;
                vec![Cover, Title, Heard, Plays, Published, Duration]
            });
            spec.labels = vec![(TrackColumn::Title, "节目".into())];
            spec.noun = ("节目", "期");
            spec.kind = Some(Rc::new(kind));
            spec.sortable = false;
            spec
        };
        Self::feed(&mut found.episode_list, entries, spec, &self.scroll, cx);
    }

    /// The first few of the songs among the rest.
    fn list_first_songs(&mut self, term: Term, cx: &mut Context<Self>) {
        let page = cx.weak_entity();
        let Some(found) = self.found.get_mut(&term) else {
            return;
        };
        let Some(overview) = found.overview.value() else {
            return;
        };
        let songs: Vec<Song> = overview.songs.items.iter().take(SONGS).cloned().collect();
        if songs.is_empty() || found.first_songs.is_some() {
            return;
        }
        let entries: Arc<[Entry]> = songs
            .iter()
            .map(|song| Entry::from(Arc::new(song.clone())))
            .collect();
        let shared = services(cx).songs.clone();
        shared.update(cx, |shared, cx| shared.add(songs, cx));
        let mut spec = ListSpec::new(source(term));
        spec.columns = Rc::new(|_, _| {
            use TrackColumn::*;
            vec![Cover, Title, Album, Like, Duration]
        });
        spec.headless = true;
        spec.sortable = false;
        spec.play_from = Some(Rc::new(move |row, cx| {
            let _ = page.update(cx, |page, cx| page.start_from(term, row, cx));
        }));
        let list = cx.new(|cx| SongList::new(entries, spec, self.scroll.clone(), cx));
        cx.observe(&list, |_, _, cx| cx.notify()).detach();
        found.first_songs = Some(list);
    }

    /// The first songs go on with the other ones that were found.
    fn start_from(&mut self, term: Term, row: usize, cx: &mut Context<Self>) {
        let Some(found) = self.found.get_mut(&term) else {
            return;
        };
        found.starts = Some(row);
        let songs = found.songs.clone();
        if songs.read(cx).is_pending() {
            return songs.update(cx, |songs, cx| songs.more(cx));
        }
        self.start(term, cx);
    }

    fn start(&mut self, term: Term, cx: &mut Context<Self>) {
        let Some(found) = self.found.get_mut(&term) else {
            return;
        };
        let songs = found.songs.read(cx);
        if songs.is_pending() {
            return;
        }
        let Some((row, overview)) = found.starts.take().zip(found.overview.value()) else {
            return;
        };
        let first: Vec<&Song> = overview.songs.items.iter().take(SONGS).collect();
        let others = songs.items.iter();
        let others = others.filter(|song| first.iter().all(|it| it.id != song.id));
        let list: Vec<Candidate> = (first.iter().copied().chain(others))
            .map(Candidate::from)
            .collect();
        let playback = services(cx).playback.clone();
        // Not while the page is held: the player looks at it.
        cx.defer(move |cx| {
            playback.update(cx, |playback, cx| {
                playback.play_list(list, Some(row), source(term), cx);
            });
        });
    }

    // Drawing.

    fn tabs(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let is_narrow = page_width(window, cx) < px(NARROW);
        let row = Tabs::new("tabs", self.tab.place())
            .items(TABS.map(|(_, label, _)| label))
            .divider(true)
            .tight(is_narrow)
            .on_change({
                let this = cx.entity();
                move |index, _, cx| this.update(cx, |this, cx| this.turn_to(TABS[index].0, cx))
            });
        let row = match self.tools(is_narrow, cx) {
            Some(tools) => row.tools(tools),
            None => row,
        };
        div()
            .px(px(metrics::GUTTER))
            .pt(px(6.))
            .pb(px(16.))
            .child(row)
    }

    fn tools(&self, is_narrow: bool, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if self.tab == Tab::All {
            return None;
        }
        let found = self.found.get(&self.shown)?;
        let total = self.tab.total(found.overview.value()?);
        let total = total.filter(|total| *total > 0 && !is_narrow);
        let theme = cx.theme();
        let total = total.map(|total| {
            let unit = TABS[self.tab.place()].2;
            div()
                .flex_none()
                .whitespace_nowrap()
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .child(format!("{} {unit}", thousands(total as usize)))
        });
        let list = found.song_list.list.clone();
        let play = list.filter(|_| self.tab == Tab::Songs).map(|list| {
            let playback = services(cx).playback.read(cx);
            let is_playing = playback.is_from_list(&source(self.shown)) && playback.is_playing();
            let (label, icon) = if is_playing {
                ("暂停", IconName::PauseFilled)
            } else {
                ("播放全部", IconName::PlayFilled)
            };
            Button::new("play-found", label)
                .small()
                .icon(icon)
                .on_click(move |_, _, cx| {
                    let list = list.clone();
                    cx.defer(move |cx| list.update(cx, |list, cx| list.play_all(cx)));
                })
        });
        Some(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(12.))
                .children(total)
                .children(play),
        )
    }

    /// Says that something else was looked for than what was typed.
    fn correction(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let found = self.found.get(&self.shown)?;
        let correction = found.overview.value()?.corrected.clone()?;
        let theme = cx.theme();
        let original = correction.original.clone();
        Some(
            div()
                .px(px(metrics::GUTTER))
                .mt(px(-4.))
                .pb(px(16.))
                .flex()
                .flex_wrap()
                .gap_x(px(12.))
                .gap_y(px(2.))
                .text_color(theme.text_secondary)
                .child(format!("显示的是「{}」的结果", correction.words))
                .child(
                    div()
                        .id("original")
                        .cursor_pointer()
                        .text_color(theme.text)
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .border_b_1()
                        .border_color(theme.border_strong)
                        .on_click(move |_, _, cx| search::open(original.clone(), cx))
                        .child(format!("仍然搜索「{}」", correction.original.words)),
                ),
        )
    }

    /// `None` as long as there is nothing to say.
    fn body(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(found) = self.found.get(&self.shown) else {
            return div().into_any_element();
        };
        if let Phase::Failed(error) = found.overview.phase() {
            let this = cx.entity().downgrade();
            let retry = move |_: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |this, cx| this.retry(cx));
            };
            let gone = Message::new(IconName::Search, "没能加载出来");
            return common::trouble(error, gone, retry)
                .below(px(TABS_HEIGHT))
                .into_any_element();
        }
        let Some(overview) = found.overview.value().cloned() else {
            return self.pending(window, cx).into_any_element();
        };
        if overview.order.is_empty() {
            return self.nothing(window, cx).into_any_element();
        }
        if self.tab == Tab::All {
            return self
                .overview(found, &overview, window, cx)
                .into_any_element();
        }
        let is_none = with_pieces!(found, self.tab, pieces => {
            let pieces = pieces.read(cx);
            pieces.is_whole() && pieces.items.is_empty()
        });
        if is_none == Some(true) {
            return self.none_here(&overview, cx).into_any_element();
        }
        let failed = with_pieces!(found, self.tab, pieces => {
            let pieces = pieces.read(cx);
            pieces.error().filter(|_| pieces.items.is_empty()).cloned()
        });
        if let Some(error) = failed.flatten() {
            let this = cx.entity().downgrade();
            let retry = move |_: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |this, cx| this.retry(cx));
            };
            let gone = Message::new(IconName::Search, "没能加载出来");
            return common::trouble(&error, gone, retry)
                .below(px(TABS_HEIGHT))
                .into_any_element();
        }
        self.kind(found, window, cx).into_any_element()
    }

    fn overview(
        &self,
        found: &Found,
        all: &SearchOverview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let is_beside = page_width(window, cx) >= px(BESIDE);
        let has_songs = all.order.contains(&SearchKind::Songs);
        let songs = |cx: &mut Context<Self>| {
            let list = found.first_songs.clone()?;
            Some(self.section(Tab::Songs, all, cx).child(list))
        };
        let top = all.best.as_ref().map(|best| {
            let best = best::card(best, is_beside, window, cx);
            let best = Section::new("best", "最匹配").child(best);
            let songs = has_songs.then(|| songs(cx)).flatten();
            if is_beside {
                div()
                    .flex()
                    .child(
                        div()
                            .flex_none()
                            .w(px(metrics::GUTTER + best::WIDTH))
                            .flex()
                            .flex_col()
                            .child(best),
                    )
                    .child(div().flex_1().min_w_0().children(songs))
            } else {
                div().child(best).children(songs)
            }
        });
        let is_paired = top.is_some();
        let mut body = div().children(top);
        for kind in &all.order {
            let tab = Tab::of(*kind);
            let section = match kind {
                SearchKind::Songs if is_paired => None,
                SearchKind::Songs => songs(cx),
                SearchKind::Playlists => self.shelf(tab, all, &all.playlists, playlist_card, cx),
                SearchKind::Albums => self.shelf(tab, all, &all.albums, album_card, cx),
                SearchKind::Artists => self.shelf(tab, all, &all.artists, artist_card, cx),
                SearchKind::Podcasts => self.shelf(tab, all, &all.podcasts, podcast_card, cx),
                SearchKind::Episodes => {
                    let items: Vec<_> = (all.episodes.items.iter().take(ROWS))
                        .map(|it| Arc::new(it.clone()))
                        .collect();
                    let count = items.len();
                    let group = podcast_episodes::Group::new(items, source(self.shown));
                    let grid =
                        CardGrid::new(CardShape::Row, count, move |at, width, window, cx| {
                            episode_card(&group, at, width, window, cx)
                        });
                    Some(self.section(tab, all, cx).child(grid))
                }
                SearchKind::Users => {
                    let users: Vec<_> = all.users.items.iter().take(ROWS).cloned().collect();
                    let grid =
                        CardGrid::new(people::SHAPE, users.len(), move |at, width, window, cx| {
                            people::row(&users[at], people::Among::Found, width, window, cx)
                                .into_any_element()
                        });
                    Some(self.section(tab, all, cx).child(grid))
                }
            };
            body = body.children(section);
        }
        body
    }

    fn section(&self, tab: Tab, all: &SearchOverview, cx: &mut Context<Self>) -> Section {
        let (_, label, unit) = TABS[tab.place()];
        let more = match tab.total(all) {
            Some(total) => format!("全部 {} {unit}", thousands(total as usize)),
            None => "查看全部".into(),
        };
        let this = cx.entity();
        Section::new(label, label).more(more, move |_, cx| {
            this.update(cx, |this, cx| this.turn_to(tab, cx));
        })
    }

    fn shelf<T: Clone + 'static>(
        &self,
        tab: Tab,
        all: &SearchOverview,
        items: &Excerpt<T>,
        card: CardOf<T>,
        cx: &mut Context<Self>,
    ) -> Option<Section> {
        let items: Vec<T> = items.items.iter().take(SHELF).cloned().collect();
        if items.is_empty() {
            return None;
        }
        let shape = shape(tab);
        let shelf = Shelf::new(
            TABS[tab.place()].1,
            items.len(),
            move |at, width, window, cx| card(&items[at], width, window, cx),
        );
        Some(self.section(tab, all, cx).child(shelf.shape(shape)))
    }

    /// Everything of one kind, as far as it was asked for.
    fn kind(&self, found: &Found, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let list = |listed: &Listed| listed.list.clone().map(|list| list.into_any_element());
        let tab = self.tab;
        let content = match tab {
            Tab::All => None,
            Tab::Songs => list(&found.song_list),
            Tab::Lyrics => list(&found.lyric_list),
            Tab::Episodes => list(&found.episode_list),
            Tab::Playlists => grid(&found.playlists, tab, playlist_card, cx),
            Tab::Albums => grid(&found.albums, tab, album_card, cx),
            Tab::Artists => grid(&found.artists, tab, artist_card, cx),
            Tab::Podcasts => grid(&found.podcasts, tab, podcast_card, cx),
            Tab::Users => grid(&found.users, tab, user_card, cx),
        };
        let Some(content) = content else {
            return div().child(self.pending(window, cx));
        };
        let end = with_pieces!(found, tab, pieces => {
            div()
                .children(pieces::at_end(pieces, px(NEAR_END), cx))
                .children(pieces::end_row(pieces, cx))
        });
        div().child(content).children(end)
    }

    fn none_here(&self, all: &SearchOverview, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let words = match &all.corrected {
            Some(correction) => correction.words.clone(),
            None => self.shown.words(),
        };
        let (_, label, _) = TABS[self.tab.place()];
        let this = cx.entity();
        Message::new(IconName::Search, format!("没有和「{words}」有关的{label}"))
            .text("别的类别里有")
            .action(
                Button::new("to-all", "看综合结果").on_click(move |_, _, cx| {
                    this.update(cx, |this, cx| this.turn_to(Tab::All, cx));
                }),
            )
            .below(px(TABS_HEIGHT))
    }

    fn nothing(&self, window: &Window, cx: &App) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let hot = self.hot.value().filter(|hot| !hot.is_empty()).map(|hot| {
            let chips = hot.iter().take(TRY).map(|hot| {
                let words = hot.words.clone();
                Chip::new(SharedString::from(words.clone()), words.clone())
                    .on_click(move |_, _, cx| search::go(&words, cx))
            });
            div()
                .px(px(metrics::GUTTER))
                .py(px(20.))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(12.))
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .child("大家在搜")
                .child(
                    div()
                        .max_w(px(520.))
                        .flex()
                        .flex_wrap()
                        .justify_center()
                        .gap(px(8.))
                        .children(chips),
                )
        });
        // Both together stand in the middle.
        let bars = metrics::TOP_BAR + metrics::BAR_ROOM + 24.;
        let height = window.viewport_size().height - px(bars + TABS_HEIGHT);
        let title = format!("没有找到「{}」", self.shown.words());
        let message = Message::new(IconName::Search, title)
            .text("看看有没有错字，或者换个短一点的词")
            .action(
                Button::new("to-local", "去本地与下载里找")
                    .icon(IconName::HardDrive)
                    .on_click(|_, _, cx| navigator::go(Route::Local, cx)),
            );
        div()
            .min_h(height)
            .flex()
            .flex_col()
            .justify_center()
            .child(message)
            .children(hot)
    }

    /// The same places while nothing is known.
    fn pending(&self, window: &Window, cx: &App) -> Div {
        let shelf = |shape: CardShape| {
            let shelf = Shelf::new("pending-shelf", 8, move |at, width, _, _| {
                Card::loading(shape, width, at).into_any_element()
            });
            shelf.shape(shape)
        };
        let table = |count: usize, columns: Vec<TrackColumn>| {
            TrackTable::new("pending", count, &self.scroll, |index, _, _| {
                TrackRow::loading(index, index)
            })
            .columns(move |_| columns.clone())
        };
        use TrackColumn::*;
        match self.tab {
            Tab::All => {
                let is_beside = page_width(window, cx) >= px(BESIDE);
                let best = Section::new("best", "最匹配").child(best::pending(is_beside, cx));
                let songs = table(SONGS, vec![Cover, Title, Album, Duration]).headless();
                let songs = Section::new("songs", "歌曲").child(songs);
                let top = if is_beside {
                    div()
                        .flex()
                        .child(
                            div()
                                .flex_none()
                                .w(px(metrics::GUTTER + best::WIDTH))
                                .flex()
                                .flex_col()
                                .child(best),
                        )
                        .child(div().flex_1().min_w_0().child(songs))
                } else {
                    div().child(best).child(songs)
                };
                let playlists = Section::new("playlists", "歌单").child(shelf(CardShape::Square));
                div().child(top).child(playlists)
            }
            Tab::Songs => {
                let columns = vec![Index, Cover, Title, Album, Like, Duration];
                div().child(table(12, columns))
            }
            Tab::Lyrics => div().child(table(12, vec![Cover, Title, Artists, Duration])),
            Tab::Episodes => {
                let table = table(12, vec![Cover, Title, Plays, Published, Duration]);
                div().child(table.labels([(Title, "节目".into())]))
            }
            Tab::Users => div().child(CardGrid::new(people::SHAPE, 12, |at, width, _, _| {
                people::pending(people::Among::Found, width, at).into_any_element()
            })),
            tab => {
                let shape = shape(tab);
                div().child(CardGrid::new(shape, 12, move |at, width, _, _| {
                    Card::loading(shape, width, at).into_any_element()
                }))
            }
        }
    }
}

/// The room of the tabs, for what stands in the middle of the rest.
const TABS_HEIGHT: f32 = 66.;

fn source(term: Term) -> Source {
    Source {
        origin: Origin::Search,
        name: term.words(),
        scene: Scene::Search,
    }
}

type CardOf<T> = fn(&T, Pixels, &mut Window, &mut App) -> AnyElement;

fn shape(tab: Tab) -> CardShape {
    match tab {
        Tab::Artists => CardShape::Round,
        Tab::Users => people::SHAPE,
        _ => CardShape::Square,
    }
}

fn grid<T: Clone + 'static>(
    pieces: &Entity<Pieces<T>>,
    tab: Tab,
    card: CardOf<T>,
    cx: &App,
) -> Option<AnyElement> {
    let state = pieces.read(cx);
    if state.items.is_empty() {
        return None;
    }
    let (count, pieces) = (state.items.len(), pieces.clone());
    let grid = CardGrid::new(shape(tab), count, move |at, width, window, cx| {
        let item = pieces.read(cx).items.get(at).cloned();
        match item {
            Some(item) => card(&item, width, window, cx),
            None => div().into_any_element(),
        }
    });
    Some(grid.into_any_element())
}

fn playlist_card(
    playlist: &PlaylistSummary,
    width: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    cards::playlist(playlist, CardShape::Square, width, window, cx).into_any_element()
}

fn album_card(
    album: &AlbumSummary,
    width: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    cards::album(album, CardShape::Square, width, window, cx).into_any_element()
}

fn artist_card(
    artist: &ArtistSummary,
    width: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    cards::artist(artist, width, window, cx).into_any_element()
}

fn podcast_card(
    podcast: &PodcastSummary,
    width: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let card = cards::podcast(podcast, None, 0, CardShape::Square, width, window, cx);
    if podcast.fee == PodcastFee::Free {
        card.into_any_element()
    } else {
        card.badge("付费").into_any_element()
    }
}

fn user_card(person: &Person, width: Pixels, window: &mut Window, cx: &mut App) -> AnyElement {
    people::row(person, people::Among::Found, width, window, cx).into_any_element()
}

fn episode_card(
    group: &podcast_episodes::Group,
    at: usize,
    width: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let episode = group.episodes[at].clone();
    let id = episode.id;
    let side = Card::cover_size(CardShape::Row, width);
    let art = podcast_episodes::art(&episode.artwork, side, window, cx);
    let (play, for_menu) = (group.clone(), group.clone());
    Card::new(
        ("episode", id.0),
        CardShape::Row,
        width,
        episode.title.clone(),
    )
    .cover(art)
    .details(format!(
        "{} · {}",
        episode.podcast.title,
        length(episode.duration)
    ))
    .playing(is_playing(id, cx))
    .on_open(move |_, _, cx| navigator::go(Route::Episode(id), cx))
    .on_play(move |_, _, cx| play.play(at, cx))
    .menu(move |_, cx| {
        let group = for_menu.clone();
        let start: crate::song_list::Start = Rc::new(move |cx| group.play(at, cx));
        let source = for_menu.source.clone();
        podcast_episodes::menu(vec![episode.clone()], source, start, cx)
    })
    .into_any_element()
}

impl Page for SearchPage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn headline(_: &Entity<Self>, _: &mut Window, _: &mut App) -> Option<Headline> {
        None
    }

    fn show_playing(this: &Entity<Self>, cx: &mut App) {
        this.update(cx, |this, cx| {
            this.turn_to(Tab::Songs, cx);
            this.shows_playing = true;
            this.settle(cx);
        });
    }
}

impl Render for SearchPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_stale = self.shown != self.term;
        let opacity = transition(
            "stale",
            if is_stale { STALE } else { 1. },
            motion::fade(),
            window,
            cx,
        );
        let body = self.body(window, cx);
        let turned = self.turned.filter(|_| !is_stale);
        let body = common::come(div().child(body), turned, window, cx);
        let results = div()
            .relative()
            .when(opacity < 1., |results| results.opacity(opacity))
            .children(self.correction(cx))
            .child(body)
            // Nothing in there is what was asked for.
            .when(is_stale, |results| {
                results.child(div().absolute().inset_0().occlude())
            });
        let mut frame = PageFrame::new("search", &self.scroll)
            .child(self.tabs(window, cx))
            .child(results);
        let list = self.found.get(&self.shown).and_then(|found| {
            let listed = match self.tab {
                Tab::Songs => &found.song_list,
                Tab::Lyrics => &found.lyric_list,
                Tab::Episodes => &found.episode_list,
                Tab::All => return found.first_songs.clone(),
                _ => return None,
            };
            listed.list.clone()
        });
        if let Some(list) = list {
            if self.tab != Tab::All {
                frame = frame.guide(list.read(cx).guide(cx));
            }
            for floating in SongList::above(&list, window, cx) {
                frame = frame.above(floating);
            }
        }
        ComponentUse::new(&META).tag(frame)
    }
}
