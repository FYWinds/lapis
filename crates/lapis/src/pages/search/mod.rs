//! The search results: an overview and one tab for each kind. A single page is
//! reused for all searches, so a new search only replaces the results. The old
//! results stay on screen, dimmed, until the new ones arrive. Results of earlier
//! searches are kept for when the user goes back.

mod best;
mod body;
mod episodes;
mod found;
mod lists;
mod own;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Global, IntoElement, Render, Subscription,
    Task, WeakEntity, Window, div, prelude::*, px,
};
use gpui_base::transition;
use lapis_model::{
    AlbumSummary, ArtistSummary, HotSearch, Load, Origin, Phase, PodcastSummary, Scene, SearchKind,
    SearchOverview, UserId,
};
use lapis_player::queue::Source;
use lapis_ui::format::thousands;
use lapis_ui::{
    ActiveTheme, Button, ComponentMeta, ComponentUse, IconName, PageFrame, PageScroll, Tabs,
    component_meta, metrics, motion, page_width,
};

pub use self::episodes::Episodes;
use self::found::Found;
use self::own::Why;
use super::common;
use super::listing::Listing;
use crate::app::keys::FocusSearch;
use crate::playing::playback::Turned;
use crate::search::{self, Term};
use crate::services::services;
use crate::shell::account;
use crate::shell::navigator::{self, Headline, Page};
use crate::shell::route::Route;
use crate::song_list::{self, SongList};
use crate::text;

static META: ComponentMeta = component_meta!("SearchPage");

/// Below this page width, the tabs are closer together.
const NARROW: f32 = 640.;

const SONGS: usize = 5;

const STALE: f32 = 0.4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    All,
    /// The user's own music.
    Own,
    Songs,
    Playlists,
    Albums,
    Artists,
    Podcasts,
    Episodes,
    Lyrics,
    Users,
}

const TABS: [Tab; 10] = [
    Tab::All,
    Tab::Own,
    Tab::Songs,
    Tab::Playlists,
    Tab::Albums,
    Tab::Artists,
    Tab::Podcasts,
    Tab::Episodes,
    Tab::Lyrics,
    Tab::Users,
];

impl Tab {
    fn name(self) -> &'static str {
        match self {
            Self::All => text::search::mixed(),
            Self::Own => text::search::own_tab(),
            Self::Songs => text::common::song(),
            Self::Playlists => text::common::playlist(),
            Self::Albums => text::common::album(),
            Self::Artists => text::common::artist(),
            Self::Podcasts => text::common::podcast(),
            Self::Episodes => text::common::episode(),
            Self::Lyrics => text::common::lyrics(),
            Self::Users => text::search::users(),
        }
    }

    /// The number of results in this tab, as text.
    fn counted(self, total: u32) -> String {
        let count = thousands(total as usize);
        match self {
            // These tabs have no total.
            Self::All | Self::Own | Self::Lyrics => count,
            Self::Songs => text::common::songs(count),
            Self::Playlists => text::search::playlist_count(count),
            Self::Albums => text::search::album_count(count),
            Self::Artists => text::search::artist_count(count),
            Self::Podcasts => text::search::podcast_count(count),
            Self::Episodes => text::common::episodes(count),
            Self::Users => text::search::user_count(count),
        }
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
            Self::All | Self::Own | Self::Lyrics => None,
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

pub struct SearchPage {
    /// The latest search.
    term: Term,
    /// The search whose results are on screen.
    shown: Term,
    found: HashMap<Term, Found>,
    tab: Tab,
    turned: Option<Instant>,
    hot: Load<Vec<HotSearch>>,
    user: Option<UserId>,
    shows_playing: bool,
    scroll: PageScroll,
    /// Contains the results. Not a tab stop itself.
    results: FocusHandle,
    asking: Task<()>,
    /// Waits for more changes to the user's own music.
    own_changing: Option<Task<()>>,
    _watching: [Subscription; 4],
}

struct Open(WeakEntity<SearchPage>);

impl Global for Open {}

/// Returns the search page. An existing page is reused for the new search.
pub fn open(term: Term, cx: &mut App) -> Entity<SearchPage> {
    let user = me(cx);
    let open = cx.try_global::<Open>().and_then(|open| open.0.upgrade());
    if let Some(page) = open.filter(|page| page.read(cx).user == user) {
        // The navigator calls this and is still borrowed, so `turn` has to wait.
        let turned = page.clone();
        cx.defer(move |cx| turned.update(cx, |page, cx| page.turn(term, cx)));
        return page;
    }
    let page = cx.new(|cx| SearchPage::new(term, user, cx));
    cx.set_global(Open(page.downgrade()));
    page
}

/// Shows the results in the user's own music, if the page is open.
pub fn show_own(cx: &mut App) {
    let open = cx.try_global::<Open>().and_then(|open| open.0.upgrade());
    if let Some(page) = open {
        page.update(cx, |page, cx| page.turn_to(Tab::Own, cx));
    }
}

/// Searches the user's own music for the same words again.
pub fn search_own_again(cx: &mut App) {
    let open = cx.try_global::<Open>().and_then(|open| open.0.upgrade());
    if let Some(page) = open {
        page.update(cx, |page, cx| page.find_own(page.term, Why::Asked, cx));
    }
}

fn me(cx: &App) -> Option<UserId> {
    let library = services(cx).library.read(cx);
    library.user_id()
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
        let weak = cx.weak_entity();
        let watching = search::watch_own(cx, move |cx| {
            let _ = weak.update(cx, Self::own_changed);
        });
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
            results: cx.focus_handle(),
            asking: Task::ready(()),
            own_changing: None,
            _watching: watching,
        };
        search::take_asked(term);
        this.look_for(term, Why::Asked, cx);
        this
    }

    // Switching between searches.

    /// Switches to another search, which may be one from the history.
    fn turn(&mut self, term: Term, cx: &mut Context<Self>) {
        let is_asked_anew = search::take_asked(term);
        let why = if is_asked_anew {
            Why::Asked
        } else {
            Why::Returned
        };
        if term == self.term {
            if is_asked_anew && self.tab == Tab::Own {
                self.turn_to(Tab::All, cx);
            }
            return self.find_own(term, why, cx);
        }
        if self.term == self.shown {
            let left_at = (self.tab, self.scroll.offset());
            if let Some(found) = self.found.get_mut(&self.term) {
                found.left_at = Some(left_at);
                // For the list, this is still the same page.
                if let Some(songs) = found.listing(self.tab).and_then(Listing::songs) {
                    songs.update(cx, SongList::leave);
                }
            }
        }
        self.term = term;
        if is_asked_anew && self.tab == Tab::Own {
            // A new search is for everything.
            self.tab = Tab::All;
        }
        let back_to = self.found.get(&term).and_then(|found| found.left_at);
        if let Some((tab, offset)) = back_to.filter(|_| !is_asked_anew) {
            self.shown = term;
            self.tab = tab;
            self.turned = None;
            self.scroll.jump(offset);
        }
        // Drop the results of searches that are no longer in the history.
        let shown = self.shown;
        if let Some(navigator) = navigator::installed(cx) {
            let routes: Vec<Route> = navigator.read(cx).routes().collect();
            let is_open = |term: &Term| routes.contains(&Route::Search(*term));
            (self.found).retain(|term, _| *term == shown || is_open(term));
        }
        self.look_for(term, why, cx);
    }

    fn look_for(&mut self, term: Term, why: Why, cx: &mut Context<Self>) {
        if !self.found.contains_key(&term) {
            let found = self.begin(term, cx);
            self.found.insert(term, found);
        }
        self.find_own(term, why, cx);
        self.ask(term, cx);
        self.want(self.tab, cx);
        self.settle(cx);
    }

    /// Requests the overview unless it is loaded or loading.
    fn ask(&mut self, term: Term, cx: &mut Context<Self>) {
        let Some(found) = self.found.get_mut(&term) else {
            return;
        };
        if matches!(found.overview.phase(), Phase::Ready | Phase::Loading) {
            return;
        }
        found.overview.begin();
        let answer = services(cx).ask(|it| it.search(term.query()));
        found.asking = cx.spawn(async move |this, cx| {
            let answer = answer.await.map(Arc::new);
            let _ = this.update(cx, |this, cx| {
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

    /// The search results do not say whether the best match is already in the
    /// user's collection.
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
        let answer = services(cx).ask(|it| it.hot_searches());
        self.asking = cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.hot.finish(answer);
                cx.notify();
            });
        });
    }

    /// Requests the first results of a tab.
    fn want(&self, tab: Tab, cx: &mut Context<Self>) {
        if let Some(found) = self.found.get(&self.term) {
            let pieces = found.pieces(tab);
            if let Some(pieces) = pieces.filter(|pieces| pieces.is_pending(cx)) {
                pieces.more(cx);
            }
        }
    }

    fn came(&mut self, term: Term, cx: &mut Context<Self>) {
        self.list_songs(term, cx);
        self.list_lyrics(term, cx);
        self.list_episodes(term, cx);
        self.start(term, cx);
        self.settle(cx);
    }

    /// Whether the current tab has something to show, which can also be an error
    /// or an empty state.
    fn is_ready(&self, term: Term, cx: &App) -> bool {
        let Some(found) = self.found.get(&term) else {
            return false;
        };
        if self.tab == Tab::Own {
            return found.own.is_some();
        }
        match found.overview.phase() {
            Phase::Failed(_) => return true,
            Phase::Ready => {}
            Phase::Idle | Phase::Loading => return false,
        }
        let is_empty = (found.overview.value()).is_some_and(|it| it.order.is_empty());
        is_empty || !(found.pieces(self.tab)).is_some_and(|pieces| pieces.is_pending(cx))
    }

    /// Switches to the new results once they are ready.
    fn settle(&mut self, cx: &mut Context<Self>) {
        if self.term != self.shown && self.is_ready(self.term, cx) {
            self.shown = self.term;
        }
        if self.shows_playing
            && let Some(found) = self.found.get(&self.shown)
            && let Some(songs) = found.listing(self.tab).and_then(Listing::songs)
        {
            self.shows_playing = false;
            songs.read(cx).show_playing(cx);
        }
        self.show_lists(cx);
        cx.notify();
    }

    /// Tells the lists whether they are on screen. While the results of the
    /// previous search are still there, none of them counts.
    fn show_lists(&mut self, cx: &mut App) {
        let here = (self.term == self.shown).then_some((self.shown, self.tab));
        for (term, found) in &mut self.found {
            for (tab, listing) in found.listings() {
                listing.set_shown(here == Some((*term, tab)), cx);
            }
        }
    }

    fn turn_to(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab == tab {
            return;
        }
        let before = std::mem::replace(&mut self.tab, tab);
        self.turned = Some(Instant::now());
        if before == Tab::Own {
            self.catch_up_on_own(cx);
        }
        self.want(tab, cx);
        // The results on screen may be from the previous search.
        self.shown = self.term;
        self.show_lists(cx);
        self.scroll.jump(px(0.));
        cx.notify();
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        self.ask(self.term, cx);
        let found = self.found.get(&self.term);
        if let Some(pieces) = found.and_then(|found| found.pieces(self.tab)) {
            pieces.retry(cx);
        }
        cx.notify();
    }

    // Rendering.

    fn tabs(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let is_narrow = page_width(window, cx) < px(NARROW);
        let has_own = account::is_signed_in(cx);
        let tabs = (TABS.into_iter()).filter(|tab| *tab != Tab::Own || has_own);
        let row = Tabs::new("tabs", self.tab)
            .items(tabs.map(|tab| (tab, tab.name())))
            .divider(true)
            .tight(is_narrow)
            .on_change({
                let this = cx.entity();
                move |tab, _, cx| this.update(cx, |this, cx| this.turn_to(tab, cx))
            });
        let own = self.found.get(&self.shown).and_then(|found| {
            let count = found.own.as_ref()?.len();
            Some(count).filter(|count| *count > 0)
        });
        let row = match own {
            Some(count) => row.count(Tab::Own, thousands(count)),
            None => row,
        };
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
            div()
                .flex_none()
                .whitespace_nowrap()
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .child(self.tab.counted(total))
        });
        let list = found.song_list.songs().cloned();
        let play = list.filter(|_| self.tab == Tab::Songs).map(|list| {
            let playback = services(cx).playback.read(cx);
            let is_playing = playback.plays_list(&source(self.shown)) == Some(true);
            let (label, icon) = if is_playing {
                (text::common::pause(), IconName::PauseFilled)
            } else {
                (text::common::play_all(), IconName::PlayFilled)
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

    /// The notice that the service corrected the search terms.
    fn correction(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let found = (self.found.get(&self.shown)).filter(|_| self.tab != Tab::Own)?;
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
                .child(text::search::corrected(&correction.words))
                .child(
                    div()
                        .id("original")
                        .cursor_pointer()
                        .text_color(theme.text)
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .border_b_1()
                        .border_color(theme.border_strong)
                        .on_click(move |_, _, cx| search::open(original.clone(), cx))
                        .child(text::search::corrected_original(&correction.original.words)),
                ),
        )
    }
}

fn source(term: Term) -> Source {
    Source {
        origin: Origin::Search,
        name: term.words(),
        scene: Scene::Search,
    }
}

impl Page for SearchPage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn returned(this: &Entity<Self>, cx: &mut App) {
        let route = navigator::installed(cx).map(|it| it.read(cx).current().route);
        if let Some(Route::Search(term)) = route {
            this.update(cx, |this, cx| this.turn(term, cx));
        }
    }

    fn headline(_: &Entity<Self>, _: &mut Window, _: &mut App) -> Option<Headline> {
        None
    }

    /// The down key goes to the first result, and the up key back to the search
    /// field.
    fn steer(this: &Entity<Self>, down: bool, window: &mut Window, cx: &mut App) -> bool {
        let page = this.read(cx);
        if page.term != page.shown || !page.is_ready(page.term, cx) {
            return false;
        }
        let results = page.results.clone();
        // A click between the results focuses the container itself.
        let is_in = results.contains_focused(window, cx) && !results.is_focused(window);
        // In a row of a user, only the follow button takes the focus. Enter must
        // not follow or unfollow someone by accident.
        if down && !is_in && page.tab != Tab::Users {
            page.scroll.to_top();
            window.focus(&results, cx);
            window.focus_next(cx);
        } else if !down && is_in {
            window.dispatch_action(Box::new(FocusSearch), cx);
        }
        true
    }

    fn show_playing(this: &Entity<Self>, cx: &mut App) {
        this.update(cx, |this, cx| {
            let queue = &services(cx).playback.read(cx).snapshot().queue;
            let source = queue.current().and_then(|it| it.source);
            let is_own = source.is_some_and(|it| it.origin == Origin::OwnSearch);
            this.turn_to(if is_own { Tab::Own } else { Tab::Songs }, cx);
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
        if !is_stale && self.is_ready(self.shown, cx) {
            song_list::arrived(window, cx);
        }
        let turned = self.turned.filter(|_| !is_stale);
        let body = common::come(div().child(body), turned, window, cx);
        let results = div()
            .relative()
            .track_focus(&self.results)
            .when(opacity < 1., |results| results.opacity(opacity))
            .children(self.correction(cx))
            .child(body)
            // Block clicks on results of the previous search.
            .when(is_stale, |results| {
                results.child(div().absolute().inset_0().occlude())
            });
        let mut frame = PageFrame::new("search", &self.scroll)
            .child(self.tabs(window, cx))
            .child(results);
        let found = self.found.get(&self.shown);
        if let Some(listing) = found.and_then(|found| found.listing(self.tab)) {
            frame = match self.tab {
                Tab::All => listing.over(frame, window, cx),
                _ => listing.frame(frame, window, cx),
            };
        }
        ComponentUse::new(&META).tag(frame)
    }
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use futures_lite::future::block_on;
    use gpui::{TestAppContext, VisualTestContext};
    use lapis_model::{Playability, PlaylistId, Song, SongId, Track, TrackEntry};

    use super::*;
    use crate::data::library::SongsChange;
    use crate::made_up::{self, until, until_in_time};
    use crate::player;

    fn page(cx: &App) -> Entity<SearchPage> {
        let page = cx.global::<Open>().0.upgrade();
        page.expect("the search page should be open")
    }

    fn list(cx: &App) -> Option<Entity<SongList>> {
        let page = page(cx).read(cx);
        let found = page.found.get(&page.term)?;
        found.listing(page.tab)?.songs().cloned()
    }

    /// The only selected row, if the list has the focus.
    fn selected(cx: &mut VisualTestContext) -> Option<usize> {
        cx.update(|window, cx| list(cx)?.read(cx).steered(window))
    }

    #[gpui::test]
    fn arrow_keys_go_from_the_field_to_the_results_and_back(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let cx = made_up::shell(cx);

        // The second press comes before the results.
        cx.simulate_keystrokes("ctrl-k");
        cx.run_until_parked();
        cx.simulate_input("a");
        cx.simulate_keystrokes("enter down down");
        until(cx, "the songs", |cx| list(cx).is_some());
        cx.run_until_parked();
        assert_eq!(selected(cx), Some(1));

        // These keys also open the player page.
        cx.simulate_keystrokes("ctrl-enter");
        until(cx, "the song in the queue", |cx| {
            let queue = &services(cx).playback.read(cx).snapshot().queue;
            queue.source().is_some()
        });
        assert!(!cx.read(player::is_open));

        // Going back restores the selection.
        cx.update(|_, cx| navigator::go(Route::Cloud, cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("alt-left");
        cx.run_until_parked();
        assert_eq!(selected(cx), Some(1));

        cx.simulate_keystrokes("up");
        assert_eq!(selected(cx), Some(0));
        cx.simulate_keystrokes("up");
        cx.run_until_parked();
        let is_in_field = |cx: &mut VisualTestContext| {
            cx.update(|window, _| window.context_stack().iter().any(|it| it.contains("Input")))
        };
        assert!(is_in_field(cx));

        // The other tabs have cards.
        cx.simulate_keystrokes("escape enter");
        cx.run_until_parked();
        cx.update(|_, cx| page(cx).update(cx, |page, cx| page.turn_to(Tab::Albums, cx)));
        cx.simulate_keystrokes("down");
        until(cx, "the albums", |cx| {
            let page = page(cx).read(cx);
            page.is_ready(page.term, cx)
        });
        cx.run_until_parked();
        let is_on_card = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| page(cx).read(cx).results.contains_focused(window, cx))
        };
        assert!(is_on_card(cx));
        cx.simulate_keystrokes("up");
        cx.run_until_parked();
        assert!(is_in_field(cx));
    }

    const SONGS_START: u64 = 9_000_000;

    /// A song that can be played. `place` tells it apart from the others.
    fn song(place: u64, title: &str) -> Song {
        let mut song = lapis_fixtures::picks(SongId(SONGS_START), 1)
            .songs
            .remove(0);
        song.id = SongId(SONGS_START + place);
        song.title = title.into();
        song.access.play = Playability::Playable;
        song
    }

    /// Fills an own playlist in the cache with songs that have these titles.
    fn keep(titles: &[&str], cx: &mut VisualTestContext) {
        until(cx, "the playlists", |cx| {
            let library = services(cx).library.read(cx);
            library.playlist(PlaylistId(2)).is_some()
        });
        let (answer, profile) = cx.read(|cx| {
            let services = services(cx);
            let answer = services.ask(|it| it.playlist(PlaylistId(2)));
            (answer, services.engine.profile())
        });
        let mut playlist = block_on(answer).unwrap();
        let entry = playlist.entries[0];
        let songs = (0..).zip(titles);
        playlist.songs = songs.map(|(place, title)| song(place, title)).collect();
        let entries = playlist.songs.iter().map(|song| TrackEntry {
            song: song.id,
            ..entry
        });
        playlist.entries = entries.collect();
        block_on(profile.cache_playlist(playlist)).unwrap();
    }

    /// The places of the own results among the songs from [`keep`].
    fn own(cx: &App) -> Option<Vec<u64>> {
        let page = page(cx).read(cx);
        let songs = page.found.get(&page.term)?.own.as_ref()?.songs();
        let place = |track| match track {
            Track::Song(id) => id.0 - SONGS_START,
            _ => unreachable!(),
        };
        Some(songs.map(place).collect())
    }

    #[gpui::test]
    fn own_results_follow_the_music_but_keep_the_rows_in_place(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let cx = made_up::shell(cx);
        keep(&["Other"], cx);
        cx.simulate_keystrokes("ctrl-k");
        cx.run_until_parked();
        cx.simulate_input("quartz");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        until(cx, "no results", |cx| own(cx) == Some(vec![]));

        // The same search again, on this page and from another one.
        keep(&["Other", "The Quartz"], cx);
        cx.simulate_keystrokes("ctrl-k enter");
        until(cx, "the first song", |cx| own(cx) == Some(vec![1]));
        cx.update(|_, cx| navigator::go(Route::Cloud, cx));
        cx.run_until_parked();
        keep(&["Other", "The Quartz", "A Quartz"], cx);
        cx.update(|_, cx| search::go("quartz", cx));
        until(cx, "the second song", |cx| own(cx) == Some(vec![1, 2]));

        // A better match is added to the playlist while a row is selected.
        cx.update(|_, cx| page(cx).update(cx, |page, cx| page.turn_to(Tab::Own, cx)));
        cx.run_until_parked();
        cx.simulate_keystrokes("down down");
        assert_eq!(selected(cx), Some(1));
        let best = song(3, "Quartz");
        let profile = cx.read(|cx| services(cx).engine.profile());
        block_on(profile.cache_songs(vec![best.clone()])).unwrap();
        let library = cx.read(|cx| services(cx).library.clone());
        let change = SongsChange::Add(vec![best.id]);
        let _adding = library.update(cx, |library, cx| {
            library.change_songs(PlaylistId(2), change, cx)
        });
        until_in_time(cx, "the best song", own::TOGETHER, |cx| {
            own(cx) == Some(vec![1, 2, 3])
        });
        cx.run_until_parked();
        assert_eq!(selected(cx), Some(1));

        // It takes its place once nobody is looking.
        cx.update(|_, cx| page(cx).update(cx, |page, cx| page.turn_to(Tab::All, cx)));
        until(cx, "the new order", |cx| own(cx) == Some(vec![3, 1, 2]));
    }

    #[gpui::test]
    fn the_songs_play_after_one_from_the_own_music(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let cx = made_up::shell(cx);
        keep(&["Quartz"], cx);
        cx.update(|_, cx| search::go("quartz", cx));
        cx.run_until_parked();
        until(cx, "the own song", |cx| own(cx) == Some(vec![0]));
        let play = |tab, cx: &mut VisualTestContext| {
            cx.update(|_, cx| page(cx).update(cx, |page, cx| page.turn_to(tab, cx)));
            until(cx, "the list", |cx| list(cx).is_some());
            let list = cx.read(list).unwrap();
            list.update(cx, |list, cx| list.play_all(cx));
        };
        let origin = |cx: &App| {
            let queue = &services(cx).playback.read(cx).snapshot().queue;
            queue.source().map(|source| source.origin)
        };
        play(Tab::Own, cx);
        until(cx, "the own music", |cx| {
            origin(cx) == Some(Origin::OwnSearch)
        });
        play(Tab::Songs, cx);
        until(cx, "the results", |cx| origin(cx) == Some(Origin::Search));
    }
}
