//! One podcast: its description and host, its episodes with their playback
//! progress, and the comments.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    App, AppContext as _, Context, Entity, FontWeight, IntoElement, Render, SharedString, Task,
    Window, div, prelude::*, px,
};
use lapis_model::{
    Cursor, Episode, EpisodeId, EpisodeMark, EpisodeOrder, Error, Load, Page as Piece, Phase,
    Podcast, PodcastFee, PodcastId, Result, Thread, Track,
};
use lapis_player::queue::Source;
use lapis_store::{CacheKey, CollectedState};
use lapis_ui::format::{Calendar, count, thousands};
use lapis_ui::{
    ActiveTheme, Badge, BadgeTone, Button, ButtonVariant, Cell, Chip, ComponentMeta, ComponentUse,
    DropdownMenu, FindField, IconButton, IconName, InputState, Menu, MenuItem, Message, PageFrame,
    PageHeader, PageScroll, Select, SelectOption, Spinner, Tabs, TrackColumn, TrackRow, TrackTable,
    component_meta, metrics, page_width, text_width,
};

use super::super::common::{come, comments, owner, section, stale, trouble};
use super::parts;
use crate::comments::Comments;
use crate::data::artwork;
use crate::data::asked::or_kept;
use crate::data::listened::Heard;
use crate::playing::playback::Turned;
use crate::services::services;
use crate::shell::navigator::{Action, HEADLINE_COVER, Headline, Page};
use crate::song_list::{BatchAct, Drawn, Kind, ListSpec, Moves, SongList, Start};
use crate::text::{common, podcasts, podcasts_podcast as text};
use crate::things::episodes;
use crate::things::song_actions::Noun;
use crate::things::song_actions::{Pick, next_words};
use crate::things::{self, Thing};
use crate::words;

static META: ComponentMeta = component_meta!("PodcastPage");

/// Up to this many episodes are loaded right away. The rest is loaded on
/// demand.
const AT_ONCE: usize = 1_000;
/// Podcasts with more than `JUMPS` episodes get a jump menu, with one entry for
/// every `STRETCH` episodes.
const JUMPS: usize = 100;
const STRETCH: usize = 50;
/// Up to this many remaining episodes are added to the last entry.
const LEFT_OVER: usize = 10;
/// Number of placeholder rows shown while loading.
const PENDING: usize = 12;
/// Minimum list width for the play count column.
const PLAYS_FROM: f32 = 820.;
/// Delay between the last keystroke and the search request.
const TYPED: Duration = Duration::from_millis(300);

fn tabs() -> [(Tab, &'static str); 2] {
    [
        (Tab::Episodes, text::episodes()),
        (Tab::Comments, common::comments()),
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Episodes,
    Comments,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Unheard,
    Begun,
    Free,
}

/// The search results for `words`.
struct Found {
    words: SharedString,
    /// The results of the previous search until the new ones arrive.
    episodes: Load<Vec<Arc<Episode>>>,
    _asking: Task<()>,
}

/// Values computed from all episodes and their playback progress. They are
/// cached because the page is redrawn too often to compute them each time.
#[derive(Default)]
struct Digest {
    /// Whether the playback progress is loaded.
    is_known: bool,
    /// The episode the play button starts: the current one, else the unfinished
    /// one played last, else the latest playable one, finished ones last.
    target: Option<Arc<Episode>>,
    begun: usize,
    free: usize,
}

type Known = Rc<RefCell<HashMap<EpisodeId, Arc<Episode>>>>;

pub struct PodcastPage {
    id: PodcastId,
    podcast: Load<Arc<Podcast>>,
    /// Number of episodes released since the user's last visit.
    fresh: u32,
    order: EpisodeOrder,
    /// The episodes loaded so far, in `order`.
    episodes: Vec<Arc<Episode>>,
    /// Cursor for the next page of episodes.
    next: Option<Cursor>,
    /// Load state of the first page, or of the page after the last episode.
    piece: Load<()>,
    fetching: Task<()>,
    /// Every episode seen so far, for rendering the rows.
    known: Known,
    digest: Digest,
    /// An unfinished episode that is not in `known` yet and was requested.
    sought: Option<EpisodeId>,
    songs: Option<Entity<SongList>>,
    filter: Filter,
    find: Entity<InputState>,
    found: Option<Found>,
    /// The row to scroll to once it is loaded.
    jump: Option<usize>,
    shows_playing: bool,
    comments: Option<Entity<Comments>>,
    tab: Tab,
    /// When the tab or filter was last changed.
    turned: Option<Instant>,
    scroll: PageScroll,
    asking: Task<()>,
}

impl PodcastPage {
    /// With `free`, the page starts with the free episodes, earliest first.
    pub fn new(id: PodcastId, free: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let services = services(cx);
        let (playback, collection) = (services.playback.clone(), services.collection.clone());
        let listened = services.listened.clone();
        cx.subscribe(&playback, |this, _, _: &Turned, cx| {
            this.look_through(cx);
            cx.notify();
        })
        .detach();
        cx.observe(&collection, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&listened, |this, _, heard, cx| this.heard(heard, cx))
            .detach();
        listened.update(cx, |listened, cx| listened.want_podcast(id, cx));
        let find = cx.new(|cx| InputState::new(window, cx).placeholder(text::find()));
        cx.observe(&find, |this, find, cx| {
            let words = find.read(cx).value();
            this.look_for(words, cx);
        })
        .detach();
        let mut this = Self {
            id,
            podcast: Load::default(),
            fresh: 0,
            order: if free {
                EpisodeOrder::Earliest
            } else {
                EpisodeOrder::Latest
            },
            episodes: Vec::new(),
            next: None,
            piece: Load::default(),
            fetching: Task::ready(()),
            known: Known::default(),
            digest: Digest::default(),
            sought: None,
            songs: None,
            filter: if free { Filter::Free } else { Filter::All },
            find,
            found: None,
            jump: None,
            shows_playing: false,
            comments: None,
            tab: Tab::Episodes,
            turned: None,
            scroll: PageScroll::new(),
            asking: Task::ready(()),
        };
        this.load(cx);
        this
    }

    // Loading.

    /// Shows the cached podcast until the service responds.
    fn load(&mut self, cx: &mut Context<Self>) {
        self.podcast.begin();
        cx.notify();
        let answer = services(cx).ask(|it| it.podcast(self.id));
        let kept = (self.podcast.value().is_none())
            .then(|| (services(cx).engine.profile()).cached(CacheKey::podcast(self.id)));
        self.asking = cx.spawn(async move |this, cx| {
            let answer = or_kept(kept, answer, |kept| {
                let _ = this.update(cx, |this, cx| {
                    this.podcast = Load::kept(Arc::new(kept.value));
                    this.renew(cx);
                });
            });
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| this.loaded(answer, cx));
        });
        self.load_first(cx);
    }

    fn loaded(&mut self, answer: Result<Podcast>, cx: &mut Context<Self>) {
        match answer {
            Ok(podcast) => {
                let profile = services(cx).engine.profile();
                drop(profile.cache(CacheKey::podcast(self.id), podcast.clone()));
                self.see(&podcast, cx);
                self.podcast = Load::ready(Arc::new(podcast));
                self.renew(cx);
            }
            Err(error) => {
                if error.is_gone() {
                    // The cached podcast is not usable either.
                    self.podcast.clear();
                } else if self.podcast.value().is_some() {
                    stale(&error, cx);
                }
                self.podcast.finish(Err(error));
            }
        }
        cx.notify();
    }

    /// Looks up the number of new episodes and marks the podcast as seen.
    fn see(&mut self, podcast: &Podcast, cx: &mut Context<Self>) {
        let state = CollectedState::from(&podcast.summary);
        let profile = services(cx).engine.profile();
        let updates = profile.updates(vec![state]);
        cx.spawn(async move |this, cx| {
            let added = updates
                .await
                .ok()
                .and_then(|updates| Some(updates.first()?.added));
            if let Err(error) = profile.see(state).await {
                log::warn!("failed to mark the podcast as seen: {error}");
            }
            let _ = this.update(cx, |this, cx| {
                this.fresh = this.fresh.max(added.unwrap_or(0));
                this.redraw_list(cx);
            });
        })
        .detach();
    }

    /// Loads the first page in the current order.
    fn load_first(&mut self, cx: &mut Context<Self>) {
        self.piece.begin();
        let (id, order) = (self.id, self.order);
        let answer = services(cx).ask(|it| it.podcast_episodes(id, order, None));
        let key = move || match order {
            EpisodeOrder::Latest => CacheKey::podcast_episodes(id),
            EpisodeOrder::Earliest => CacheKey::earliest_episodes(id),
        };
        let profile = services(cx).engine.profile();
        let kept = (self.episodes.is_empty()).then(|| profile.cached(key()));
        self.fetching = cx.spawn(async move |this, cx| {
            let answer = or_kept(kept, answer, |kept| {
                let _ = this.update(cx, |this, cx| {
                    this.take(kept.value.items, true, cx);
                    // There is more, but a cached cursor cannot be used.
                    this.next = None;
                });
            });
            let answer = answer.await;
            if let Ok(piece) = &answer {
                drop(profile.cache(key(), piece.clone()));
            }
            let _ = this.update(cx, |this, cx| this.arrived(answer, true, cx));
        });
    }

    fn arrived(&mut self, answer: Result<Piece<Episode>>, first: bool, cx: &mut Context<Self>) {
        match answer {
            Ok(piece) => {
                self.piece = Load::ready(());
                self.next = piece.next;
                self.take(piece.items, first, cx);
                self.go_on(cx);
            }
            Err(error) => self.piece.finish(Err(error)),
        }
        cx.notify();
    }

    fn take(&mut self, new: Vec<Episode>, first: bool, cx: &mut Context<Self>) {
        let new = new.into_iter().map(Arc::new);
        if first {
            self.episodes.clear();
        }
        let before = self.episodes.len();
        self.episodes.extend(new);
        let mut known = self.known.borrow_mut();
        for episode in &self.episodes[before..] {
            known.insert(episode.id, episode.clone());
        }
        drop(known);
        self.renew(cx);
    }

    /// Whether all episodes are loaded.
    fn is_whole(&self) -> bool {
        self.next.is_none() && *self.piece.phase() == Phase::Ready
    }

    /// Loads the next page if more episodes are needed without a user request.
    fn go_on(&mut self, cx: &mut Context<Self>) {
        let wants_all = self.filter != Filter::All || self.shows_playing;
        let wants_row = self.jump.is_some_and(|row| row >= self.episodes.len());
        if wants_all || wants_row || self.episodes.len() < AT_ONCE {
            self.load_more(cx);
        }
    }

    fn load_more(&mut self, cx: &mut Context<Self>) {
        let Some(next) = self.next.clone().filter(|_| !self.piece.is_loading()) else {
            return;
        };
        self.piece.begin();
        let answer = services(cx).ask(|it| it.podcast_episodes(self.id, self.order, Some(next)));
        self.fetching = cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| this.arrived(answer, false, cx));
        });
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        if self.next.is_some() {
            self.load_more(cx);
        } else {
            self.load_first(cx);
        }
        cx.notify();
    }

    fn has_price(&self) -> bool {
        let podcast = self.podcast.value();
        podcast.is_some_and(|podcast| podcast.summary.fee != PodcastFee::Free)
    }

    // List contents.

    fn passes(&self, episode: &Episode, cx: &App) -> bool {
        let listened = services(cx).listened.read(cx);
        match self.filter {
            Filter::All => true,
            Filter::Unheard => {
                !listened.is_begun(episode.id, cx) && !listened.is_finished(episode.id, cx)
            }
            Filter::Begun => listened.is_begun(episode.id, cx),
            Filter::Free => is_free(episode),
        }
    }

    /// The episodes to show, in list order.
    fn shown(&self, cx: &App) -> Vec<Arc<Episode>> {
        let all = match &self.found {
            Some(found) => found.episodes.value().map_or(&[][..], Vec::as_slice),
            None => &self.episodes,
        };
        let passes = |episode: &&Arc<Episode>| self.passes(episode, cx);
        let mut shown: Vec<_> = all.iter().filter(passes).cloned().collect();
        if self.found.is_some() {
            // The service returns search results in its own order.
            shown.sort_by_key(|episode| episode.published_at);
            if self.order == EpisodeOrder::Latest {
                shown.reverse();
            }
        }
        shown
    }

    /// Updates the list to the current episodes and filter.
    fn renew(&mut self, cx: &mut Context<Self>) {
        self.look_through(cx);
        cx.notify();
        if self.podcast.value().is_none() {
            // The list passes the podcast title on to the player.
            return;
        }
        let entries: Arc<[_]> = (self.shown(cx).iter())
            .map(|episode| episodes::entry(episode, cx))
            .collect();
        match &self.songs {
            Some(songs) => {
                songs.update(cx, |songs, cx| songs.renew(entries, Moves::Jump, cx));
            }
            None => {
                let spec = self.spec(cx);
                let songs = cx.new(|cx| SongList::new(entries, spec, self.scroll.clone(), cx));
                cx.observe(&songs, |_, _, cx| cx.notify()).detach();
                self.songs = Some(songs);
            }
        }
        self.lead(cx);
    }

    /// Scrolls to the requested row once it is loaded.
    fn lead(&mut self, cx: &mut Context<Self>) {
        if let Some(row) = self.jump.filter(|row| *row < self.episodes.len()) {
            self.jump = None;
            self.scroll.reveal_row(row);
        }
        let current = services(cx).playback.read(cx).track();
        let is_there = |episode: &Arc<Episode>| Some(Track::Episode(episode.id)) == current;
        if self.shows_playing
            && let Some(row) = self.episodes.iter().position(is_there)
        {
            self.shows_playing = false;
            self.scroll.reveal_row(row);
        }
    }

    fn redraw_list(&self, cx: &mut Context<Self>) {
        if let Some(songs) = &self.songs {
            songs.update(cx, |_, cx| cx.notify());
        }
    }

    /// Called when the playback progress changes, here or elsewhere.
    fn heard(&mut self, heard: &Heard, cx: &mut Context<Self>) {
        // The set of playable episodes may have changed as well.
        let is_other = match heard {
            Heard::Changed => self.has_price(),
            Heard::Further { podcast, .. } if *podcast == Some(self.id) => false,
            Heard::Further { .. } => return,
        };
        self.look_through(cx);
        let is_other = is_other
            || self.filter != Filter::All
                && self.songs.as_ref().is_some_and(|songs| {
                    let shown = self.shown(cx);
                    let shown = shown.iter().map(|it| Track::Episode(it.id));
                    !songs.read(cx).is_of(shown)
                });
        if is_other {
            self.renew(cx);
        } else {
            self.redraw_list(cx);
        }
    }

    /// Must be called when the episodes, the current track or the playback
    /// progress have changed.
    fn look_through(&mut self, cx: &mut Context<Self>) {
        let listened = services(cx).listened.read(cx);
        let begun = listened.begun_of(self.id, cx);
        let is_known = begun.is_some();
        let begun = begun.unwrap_or_default();
        let last = begun.iter().max_by_key(|progress| progress.at);
        let last = last.map(|progress| progress.episode);
        self.digest = Digest {
            is_known,
            target: self.target(last, cx),
            begun: begun.len(),
            free: self.episodes.iter().filter(|it| is_free(it)).count(),
        };
        if let Some(last) = last {
            self.seek(last, cx);
        }
    }

    /// Loads the episode that the play button resumes, which may be far down the
    /// list.
    fn seek(&mut self, id: EpisodeId, cx: &mut Context<Self>) {
        if self.known.borrow().contains_key(&id) || self.sought == Some(id) {
            return;
        }
        self.sought = Some(id);
        let answer = services(cx).ask(|it| it.episodes(vec![id]));
        cx.spawn(async move |this, cx| {
            let found = answer.await.unwrap_or_else(|error| {
                log::warn!("failed to load the last unfinished episode: {error}");
                Vec::new()
            });
            let Some(episode) = found.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.known.borrow_mut().insert(id, Arc::new(episode));
                this.look_through(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// `last` is the unfinished episode that was played last.
    fn target(&self, last: Option<EpisodeId>, cx: &App) -> Option<Arc<Episode>> {
        let known = self.known.borrow();
        let playback = services(cx).playback.read(cx);
        if let Some(Track::Episode(id)) = playback.track()
            && let Some(episode) = known.get(&id)
        {
            return Some(episode.clone());
        }
        let plays = |episode: &&Arc<Episode>| episodes::blocked(episode, cx).is_none();
        if let Some(episode) = last.and_then(|id| known.get(&id)).filter(plays) {
            return Some(episode.clone());
        }
        let listened = services(cx).listened.read(cx);
        let place = |episode: &&Arc<Episode>| {
            let is_new = !listened.is_finished(episode.id, cx);
            (is_new, episode.number, episode.published_at)
        };
        let all = self.episodes.iter().filter(plays);
        all.max_by_key(place).cloned()
    }

    fn source(&self) -> Source {
        let title = self.podcast.value().map(|it| it.summary.title.clone());
        episodes::source(self.id, &title.unwrap_or_default())
    }

    fn spec(&self, cx: &mut Context<Self>) -> ListSpec {
        let mut spec = ListSpec::new(self.source());
        let page = cx.entity().downgrade();
        let episodes = Rc::new(Episodes {
            page: page.clone(),
            known: self.known.clone(),
            calendar: Calendar::now(),
        });
        spec.columns = Rc::new(|width, _| {
            use TrackColumn::*;
            let mut columns = vec![Index, Title, Heard];
            if width >= px(PLAYS_FROM) {
                columns.push(Plays);
            }
            columns.extend([Published, Duration]);
            columns
        });
        spec.labels = vec![(TrackColumn::Title, common::episode().into())];
        spec.noun = Noun::Episodes;
        spec.sortable = false;
        spec.near_end = Some(Rc::new(move |cx| {
            let _ = page.update(cx, |page, cx| {
                // After a failure, the page shows a retry button instead.
                if page.found.is_none() && page.piece.error().is_none() {
                    page.load_more(cx);
                }
            });
        }));
        let own = |id, icon, label, act: fn(&[Arc<Episode>], &mut App)| {
            let episodes = episodes.clone();
            BatchAct::Own {
                id,
                icon,
                label,
                run: Rc::new(move |picks, cx| act(&episodes.of(&picks), cx)),
            }
        };
        spec.batch = vec![
            BatchAct::Play,
            BatchAct::Next,
            own(
                "batch-heard",
                IconName::Check,
                podcasts::mark_heard(),
                |all, cx| {
                    episodes::mark(all, true, cx);
                },
            ),
            own(
                "batch-unheard",
                IconName::Undo,
                text::mark_unheard(),
                |all, cx| {
                    episodes::mark(all, false, cx);
                },
            ),
            own(
                "batch-load",
                IconName::Download,
                common::download(),
                episodes::download,
            ),
        ];
        spec.kind = Some(episodes);
        spec
    }

    // User actions.

    fn turn_to(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab == tab {
            return;
        }
        self.tab = tab;
        self.turned = Some(Instant::now());
        if let Some(songs) = &self.songs {
            songs.update(cx, |songs, cx| songs.set_shown(tab == Tab::Episodes, cx));
        }
        cx.notify();
    }

    fn filter_by(&mut self, filter: Filter, cx: &mut Context<Self>) {
        if self.filter == filter {
            return;
        }
        self.filter = filter;
        self.jump = None;
        self.turned = Some(Instant::now());
        self.renew(cx);
        self.go_on(cx);
    }

    fn put_in_order(&mut self, order: EpisodeOrder, cx: &mut Context<Self>) {
        if self.order == order {
            return;
        }
        self.order = order;
        self.jump = None;
        // The new rows have nothing in common with the old ones.
        self.songs = None;
        if self.is_whole() {
            // The service would return the same episodes.
            self.episodes.reverse();
            return self.renew(cx);
        }
        self.episodes.clear();
        self.next = None;
        self.load_first(cx);
        cx.notify();
    }

    fn look_for(&mut self, words: SharedString, cx: &mut Context<Self>) {
        let words: SharedString = words.trim().to_owned().into();
        let before = self.found.as_ref().map(|found| &found.words);
        if before == Some(&words) || (before.is_none() && words.is_empty()) {
            return;
        }
        if words.is_empty() {
            self.found = None;
            return self.renew(cx);
        }
        let mut episodes = self
            .found
            .take()
            .map_or_else(Load::default, |it| it.episodes);
        episodes.begin();
        let (id, asked) = (self.id, words.clone());
        let asking = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TYPED).await;
            let answer =
                cx.update(|cx| services(cx).ask(|it| it.find_episodes(id, asked.as_ref().into())));
            let mut answer = answer.await;
            if let Ok(found) = &mut answer {
                // Search results do not include the episode number.
                let whole = this.update(cx, |this, cx| {
                    let known = this.known.borrow();
                    let bare = found.iter().filter(|it| it.number.is_none());
                    let ids = bare.map(|it| it.id).filter(|id| !known.contains_key(id));
                    let ids: Vec<_> = ids.collect();
                    (!ids.is_empty()).then(|| services(cx).ask(|it| it.episodes(ids)))
                });
                if let Ok(Some(whole)) = whole
                    && let Ok(whole) = whole.await
                {
                    for episode in whole {
                        if let Some(bare) = found.iter_mut().find(|it| it.id == episode.id) {
                            *bare = episode;
                        }
                    }
                }
            }
            let _ = this.update(cx, |this, cx| {
                let mut known = this.known.borrow_mut();
                let mut keep = |episode: Episode| {
                    let id = episode.id;
                    known.entry(id).or_insert_with(|| Arc::new(episode)).clone()
                };
                let found = answer.map(|found| found.into_iter().map(&mut keep).collect());
                drop(known);
                if let Some(state) = &mut this.found {
                    state.episodes.finish(found);
                }
                this.renew(cx);
            });
        });
        self.found = Some(Found {
            words,
            episodes,
            _asking: asking,
        });
        cx.notify();
    }

    fn jump_to(&mut self, row: usize, cx: &mut Context<Self>) {
        self.jump = Some(row);
        self.lead(cx);
        self.go_on(cx);
        cx.notify();
    }

    fn start_picking(&mut self, cx: &mut Context<Self>) {
        self.turn_to(Tab::Episodes, cx);
        if let Some(songs) = &self.songs {
            songs.update(cx, |songs, cx| {
                if songs.is_picking() {
                    songs.drop_picks(cx);
                } else {
                    songs.start_picking(cx);
                }
            });
        }
    }

    // Play button.

    fn play_label(&self, count: u32, cx: &App) -> (IconName, SharedString) {
        let listened = services(cx).listened.read(cx);
        // Wait for the playback progress, otherwise the label would change.
        let target = self.digest.target.as_ref().filter(|_| self.digest.is_known);
        let label = match target {
            None => common::play().into(),
            Some(episode) if episodes::playing(episode.id, cx) == Some(true) => {
                return (IconName::PauseFilled, common::pause().into());
            }
            Some(episode) => match episode.number {
                Some(number) if listened.is_begun(episode.id, cx) => {
                    text::resume_number(number).into()
                }
                None if listened.is_begun(episode.id, cx) => podcasts::resume().into(),
                Some(number) if number < count => text::play_number(number).into(),
                _ => text::play_latest().into(),
            },
        };
        (IconName::PlayFilled, label)
    }

    fn play(&self, cx: &mut App) {
        let Some(target) = self.digest.target.clone() else {
            return;
        };
        let place = self.episodes.iter().position(|it| it.id == target.id);
        match place {
            Some(at) => episodes::play(&self.episodes, at, self.source(), cx),
            None => episodes::play(&[target], 0, self.source(), cx),
        }
    }

    // Rendering.

    fn header(
        &self,
        podcast: &Podcast,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let summary = &podcast.summary;
        let is_empty = summary.episode_count == 0 && self.episodes.is_empty();
        let size = PageHeader::cover_size(window, cx);
        let kind = match &summary.category {
            Some(category) => format!("{} · {category}", common::podcast()),
            None => common::podcast().to_owned(),
        };
        let mut header = PageHeader::new("header", &self.scroll, summary.title.clone())
            .cover(episodes::art(&summary.artwork, size, window, cx))
            .kind(kind)
            .introduction(summary.description.clone())
            .fact(common::episodes(summary.episode_count))
            .fact(podcasts::subscribers(count(summary.subscriber_count)));
        if let Some(at) = summary.updated_at.filter(|_| !is_empty) {
            header = header.fact(text::updated(Calendar::now().on_day(at)));
        }
        if let Some(host) = podcast.host.as_ref().filter(|host| !host.name.is_empty()) {
            header = owner(header, host, window, cx);
        }
        for badge in badges(podcast) {
            header = header.badge(badge);
        }

        let (icon, label) = self.play_label(summary.episode_count, cx);
        // As wide as the longest label, so that the layout does not shift.
        let longest = text::resume_number(summary.episode_count);
        let theme = cx.theme();
        let words = text_width(longest, theme.text_body, FontWeight::MEDIUM, window, cx);
        let play = Button::new("play", label)
            .icon(icon)
            .variant(ButtonVariant::Primary)
            .min_width(words + px(48.))
            .disabled(is_empty)
            .on_click(cx.listener(|this, _, _, cx| this.play(cx)));
        let pick = (!is_empty).then(|| {
            IconButton::new("pick", IconName::ListChecks)
                .tooltip(common::select_many())
                .on_click(cx.listener(|this, _, _, cx| this.start_picking(cx)))
        });
        header = header
            .action(play)
            .action(parts::subscribe(summary, podcast.subscribed, cx));
        if let Some(pick) = pick {
            header = header.action(pick);
        }
        let thing = Thing::from(summary);
        header.action(DropdownMenu::new(
            "more",
            IconButton::new("more-button", IconName::Ellipsis).tooltip(common::more()),
            move |_, cx| things::menu(&thing, cx),
        ))
    }

    fn tab_row(&self, podcast: &Podcast, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let this = cx.entity();
        let mut row = Tabs::new("tabs", self.tab)
            .items(tabs())
            .count(
                Tab::Episodes,
                thousands(podcast.summary.episode_count as usize),
            )
            .on_change(move |tab, _, cx| {
                this.update(cx, |this, cx| this.turn_to(tab, cx));
            });
        // Once loaded, the comments have the more accurate count.
        let comments = (self.comments.as_ref())
            .and_then(|comments| comments.read(cx).count())
            .or(podcast.comment_count);
        if let Some(comments) = comments.filter(|count| *count > 0) {
            row = row.count(Tab::Comments, count(comments));
        }
        if self.tab == Tab::Episodes {
            row = row.tools(FindField::new("find", &self.find));
        }
        section().child(row.divider(true))
    }

    fn filters(&self, podcast: &Podcast, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let begun = self.digest.begun;
        let has_price = podcast.summary.fee != PodcastFee::Free;
        let free = (has_price && self.is_whole()).then_some(self.digest.free);
        let chips = [
            (Filter::All, common::all(), None),
            (Filter::Unheard, text::unheard(), None),
            (Filter::Begun, text::begun(), (begun > 0).then_some(begun)),
            (Filter::Free, text::free(), free),
        ];
        let chips = chips
            .into_iter()
            .filter(|(filter, ..)| *filter != Filter::Free || has_price)
            .map(|(filter, name, count)| {
                let chip = Chip::new(name, name)
                    .chosen(self.filter == filter)
                    .on_click(cx.listener(move |this, _, _, cx| this.filter_by(filter, cx)));
                match count {
                    Some(count) => chip.count(thousands(count)),
                    None => chip,
                }
            });
        let chips: Vec<_> = chips.collect();
        let is_list = self.filter == Filter::All && self.found.is_none();
        let jumps = is_list && podcast.summary.episode_count as usize > JUMPS;
        let jump = jumps.then(|| {
            let this = cx.entity();
            let button = Button::new("jump-button", text::jump())
                .icon_after(IconName::ChevronDown)
                .variant(ButtonVariant::Ghost)
                .small()
                .round();
            DropdownMenu::new("jump", button, move |_, cx| Self::jumps(&this, cx))
        });
        let this = cx.entity();
        let orders = [EpisodeOrder::Latest, EpisodeOrder::Earliest];
        let order = Select::new("order", usize::from(self.order == EpisodeOrder::Earliest))
            .quiet()
            .options([text::latest_first(), text::earliest_first()].map(SelectOption::new))
            .on_change(move |index, _, cx| {
                this.update(cx, |this, cx| this.put_in_order(orders[index], cx));
            });
        div()
            .px(px(metrics::GUTTER))
            .py(px(6.))
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .children(chips),
            )
            .children(jump)
            .child(order)
    }

    /// Menu entries for sections of the list in its current order, each with the
    /// month of its first episode if that is known.
    fn jumps(this: &Entity<Self>, cx: &App) -> Menu {
        let page = this.read(cx);
        let count = page
            .podcast
            .value()
            .map_or(0, |it| it.summary.episode_count) as usize;
        let count = count.max(page.episodes.len());
        let calendar = Calendar::now();
        // Episodes that are not loaded yet are assumed to be numbered in order.
        let number = |row: usize| {
            let known = page.episodes.get(row).and_then(|episode| episode.number);
            known.unwrap_or(match page.order {
                EpisodeOrder::Latest => (count - row) as u32,
                EpisodeOrder::Earliest => row as u32 + 1,
            })
        };
        let mut menu = Menu::new();
        let mut from = 0;
        while from < count {
            let to = if from + STRETCH + LEFT_OVER >= count {
                count
            } else {
                from + STRETCH
            };
            let (first, last) = (number(from), number(to - 1));
            let label = if first == last {
                common::episode_number(first)
            } else {
                text::stretch(first, last)
            };
            let mut item = MenuItem::new(label);
            let begins = page.episodes.get(from);
            if let Some(day) = begins.and_then(|episode| episodes::date(episode, &calendar)) {
                item = item.hint(day[..day.len() - 3].to_owned());
            }
            let this = this.clone();
            menu = menu.item(item.on_select(move |_, cx| {
                this.update(cx, |this, cx| this.jump_to(from, cx));
            }));
            from = to;
        }
        menu
    }

    /// Loading or error line above the list, shown when loading failed or while a
    /// filter or jump needs more episodes.
    fn status(
        &self,
        podcast: &Podcast,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let has_error = self.piece.error().is_some();
        let waits = self.filter != Filter::All || self.jump.is_some();
        if self.found.is_some() || self.is_whole() || !(has_error || waits) {
            return None;
        }
        let theme = cx.theme();
        let line = div()
            .h(px(40.))
            .px(px(metrics::GUTTER))
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(theme.text_small)
            .text_color(theme.text_secondary);
        Some(if has_error {
            let again = cx.listener(|this, _, _, cx| this.retry(cx));
            let retry = Button::new("retry-rest", common::retry());
            line.child(text::incomplete())
                .child(retry.small().on_click(again))
        } else {
            let (here, all) = (self.episodes.len(), podcast.summary.episode_count as usize);
            line.child(Spinner::new(px(14.), theme.text_secondary))
                .child(text::fetching(here, all.max(here)))
        })
    }

    /// The message shown instead of an empty list.
    fn nothing(&self, podcast: &Podcast, cx: &mut Context<Self>) -> Option<Message> {
        let again = cx.listener(|this, _: &gpui::ClickEvent, _, cx| this.retry(cx));
        let failed = |error: &Error| {
            Message::new(IconName::CircleAlert, common::not_loaded()).text(words::trouble(error))
        };
        let is_empty = (self.songs.as_ref()).is_none_or(|songs| songs.read(cx).is_empty());
        let retry = Button::new("retry-list", common::retry()).icon(IconName::RotateCw);
        if let Some(found) = &self.found {
            return match found.episodes.error() {
                Some(error) => Some(failed(error)),
                None if found.episodes.value().is_some() && is_empty => {
                    let nothing = Message::new(IconName::Search, common::nothing_found());
                    Some(nothing.text(common::try_other_words()))
                }
                None => None,
            };
        }
        if self.episodes.is_empty() {
            return match self.piece.phase() {
                Phase::Failed(error) => Some(failed(error).action(retry.on_click(again))),
                Phase::Ready => Some(no_episodes()),
                _ if podcast.summary.episode_count == 0 => Some(no_episodes()),
                _ => None,
            };
        }
        if !self.is_whole() || !is_empty {
            return None;
        }
        Some(match self.filter {
            Filter::All => no_episodes(),
            Filter::Unheard => {
                Message::new(IconName::Check, text::all_heard()).text(text::all_heard_hint())
            }
            Filter::Begun => {
                Message::new(IconName::Podcast, text::none_begun()).text(text::none_begun_hint())
            }
            Filter::Free => {
                Message::new(IconName::Podcast, text::none_free()).text(text::none_free_hint())
            }
        })
    }

    fn list(&self, podcast: &Podcast, cx: &mut Context<Self>) -> gpui::Div {
        let list = div()
            .child(self.filters(podcast, cx))
            .children(self.status(podcast, cx));
        if let Some(nothing) = self.nothing(podcast, cx) {
            return list.child(nothing);
        }
        let is_there = match &self.found {
            Some(found) => found.episodes.value().is_some(),
            None => !self.episodes.is_empty(),
        };
        match self
            .songs
            .clone()
            .filter(|songs| is_there && !songs.read(cx).is_empty())
        {
            Some(songs) => list.child(songs),
            None => list.child(self.pending()),
        }
    }

    fn pending(&self) -> TrackTable {
        TrackTable::new("pending", PENDING, &self.scroll, |index, _, _| {
            TrackRow::loading(index, index)
        })
        .columns(|_| {
            use TrackColumn::*;
            vec![Index, Title, Published, Duration]
        })
        .labels([(TrackColumn::Title, common::episode().into())])
    }
}

/// Whether the episode is free for everyone, regardless of this account.
fn is_free(episode: &Episode) -> bool {
    matches!(episode.mark, None | Some(EpisodeMark::LimitedFree))
}

fn no_episodes() -> Message {
    Message::new(IconName::Podcast, text::empty()).text(text::empty_hint())
}

fn badges(podcast: &Podcast) -> Vec<Badge> {
    let price = match podcast.summary.fee {
        PodcastFee::Free => None,
        PodcastFee::PerEpisode | PodcastFee::Whole if podcast.bought => Some(text::bought()),
        PodcastFee::PerEpisode | PodcastFee::Whole => Some(common::paid()),
        PodcastFee::Members => Some(text::members_only()),
    };
    let finished = podcast.finished.then(text::finished);
    price.into_iter().chain(finished).map(Badge::new).collect()
}

/// Renders the rows of the list as episodes.
struct Episodes {
    page: gpui::WeakEntity<PodcastPage>,
    known: Known,
    calendar: Calendar,
}

impl Episodes {
    fn get(&self, track: Track) -> Option<Arc<Episode>> {
        match track {
            Track::Episode(id) => self.known.borrow().get(&id).cloned(),
            Track::Song(_) | Track::File(_) => None,
        }
    }

    fn of(&self, picks: &[Pick]) -> Vec<Arc<Episode>> {
        picks
            .iter()
            .filter_map(|pick| self.get(pick.track))
            .collect()
    }

    /// Whether it was released since the user's last visit and not played yet.
    fn is_new(&self, episode: &Episode, cx: &App) -> bool {
        let Some(page) = self.page.upgrade() else {
            return false;
        };
        let page = page.read(cx);
        let Some(podcast) = page.podcast.value().filter(|_| page.fresh > 0) else {
            return false;
        };
        let count = podcast.summary.episode_count;
        let is_late = episode
            .number
            .is_some_and(|number| number + page.fresh > count);
        let listened = services(cx).listened.read(cx);
        is_late
            && parts::is_subscribed(&podcast.summary, podcast.subscribed, cx)
            && listened.of(episode.id, cx).is_none()
    }
}

impl Kind for Episodes {
    fn dress(&self, row: TrackRow, drawn: &Drawn<'_>, cx: &mut App) -> TrackRow {
        let Some(episode) = self.get(drawn.track) else {
            return row;
        };
        let id = episode.id;
        let day = episodes::date(&episode, &self.calendar);
        let before = drawn.before(cx).and_then(|track| self.get(track));
        let again = before.is_some_and(|it| episodes::date(&it, &self.calendar) == day);
        let new = self
            .is_new(&episode, cx)
            .then(|| Badge::new(text::new()).tone(BadgeTone::Accent).small());
        let line = parts::first_line(&episode).map(|line| line.to_owned());
        let under = div()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(6.))
            .children(new)
            .children(line.map(|line| div().min_w_0().truncate().child(line)));
        let why = episodes::blocked(&episode, cx);
        let for_page = episode.clone();
        let mut row = row
            .number(episode.number)
            .under(under)
            .on_title(move |_, _, cx| episodes::open(&for_page, cx));
        if let Some(day) = day {
            let day = if again {
                Cell::Again(day.into())
            } else {
                day.into()
            };
            row = row.cell(TrackColumn::Published, day);
        }
        if let Some(mark) = services(cx).listened.read(cx).mark(id, cx) {
            row = row.cell(TrackColumn::Heard, Cell::Any(mark.into_any_element()));
        }
        if let Some(badge) = episodes::badge(&episode) {
            row = row.mark(badge, None::<SharedString>);
        }
        if let Some(why) = why {
            return row.blocked(why);
        }
        let (icon, label) = next_words(cx);
        let source = episodes::source(episode.podcast.id, &episode.podcast.title);
        let (next, load) = (episode.clone(), episode);
        row.act("next", icon, label, None, move |_, _, cx| {
            episodes::play_next(std::slice::from_ref(&next), source.clone(), cx);
        })
        .act(
            "download",
            IconName::Download,
            common::download(),
            None,
            move |_, _, cx| {
                episodes::download(std::slice::from_ref(&load), cx);
            },
        )
    }

    fn stops(&self, track: Track, cx: &mut App) -> bool {
        (self.get(track)).is_some_and(|episode| episodes::stops(&episode, cx))
    }

    fn menu(&self, picks: Vec<Pick>, start: Start, cx: &mut App) -> Menu {
        let episodes = self.of(&picks);
        let Some(first) = episodes.first() else {
            return Menu::new();
        };
        let source = episodes::source(first.podcast.id, &first.podcast.title);
        episodes::menu(episodes, source, start, cx)
    }
}

impl Page for PodcastPage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn headline(this: &Entity<Self>, window: &mut Window, cx: &mut App) -> Option<Headline> {
        let podcast = this.read(cx).podcast.value()?.clone();
        let summary = &podcast.summary;
        let cover = episodes::art(&summary.artwork, px(HEADLINE_COVER), window, cx);
        let page = this.clone();
        let target = this.read(cx).digest.target.clone();
        Some(Headline {
            title: summary.title.clone().into(),
            cover,
            playing: target
                .as_ref()
                .is_some_and(|it| episodes::playing(it.id, cx) == Some(true)),
            play: target.map(|_| {
                let play: Action = Rc::new(move |_, cx| {
                    // Deferred because the player reads the page.
                    let page = page.clone();
                    cx.defer(move |cx| page.update(cx, |page, cx| page.play(cx)));
                });
                play
            }),
        })
    }

    fn show_playing(this: &Entity<Self>, cx: &mut App) {
        this.update(cx, |this, cx| {
            this.turn_to(Tab::Episodes, cx);
            if this.filter != Filter::All {
                this.filter_by(Filter::All, cx);
            }
            this.shows_playing = true;
            this.lead(cx);
            this.go_on(cx);
        });
    }
}

impl Render for PodcastPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = PageFrame::new(("podcast", self.id.0), &self.scroll);
        let page = match (self.podcast.value().cloned(), self.podcast.phase()) {
            (Some(podcast), _) => {
                let summary = &podcast.summary;
                let tint = artwork::tint(&summary.artwork, 0, cx);
                let frame = frame.tint(tint).child(self.header(&podcast, window, cx));
                if summary.episode_count == 0 && self.episodes.is_empty() {
                    frame.child(no_episodes())
                } else {
                    let body = match self.tab {
                        Tab::Episodes => self.list(&podcast, cx),
                        Tab::Comments => {
                            let room = page_width(window, cx);
                            let thread = Thread::Podcast(self.id);
                            comments(&mut self.comments, thread, room, window, cx)
                        }
                    };
                    let mut frame = frame.child(self.tab_row(&podcast, cx)).child(come(
                        body,
                        self.turned,
                        window,
                        cx,
                    ));
                    if let Some(songs) = self.songs.clone() {
                        if self.tab == Tab::Episodes {
                            frame = frame.guide(songs.read(cx).guide(cx));
                        }
                        for floating in SongList::above(&songs, window, cx) {
                            frame = frame.above(floating);
                        }
                    }
                    frame
                }
            }
            (None, Phase::Failed(error)) => {
                let this = cx.entity().downgrade();
                let gone = Message::new(IconName::Podcast, text::gone()).text(text::gone_hint());
                frame.child(trouble(error, gone, move |_, cx| {
                    let _ = this.update(cx, |this, cx| this.load(cx));
                }))
            }
            _ => frame
                .child(PageHeader::loading(window, cx))
                .child(
                    section().child(Tabs::new("tabs", Tab::Episodes).divider(true).items(tabs())),
                )
                .child(self.pending()),
        };
        ComponentUse::new(&META).tag(page)
    }
}
