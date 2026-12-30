//! The panel below the search field. It shows the search history and trending
//! searches. While the user types, it shows their own music that matches, and
//! suggestions from the service. The field always keeps the focus, so all keyboard
//! input for the panel goes through it.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, Context, Effect, Entity, Focusable as _, FontWeight, IntoElement,
    KeyDownEvent, LinearMask, MaskStop, MouseButton, MouseMoveEvent, Pixels, Render, Role,
    ScrollHandle, SharedString, Task, Window, canvas, div, point, prelude::*, px, with_effect,
};
use gpui_base::input::{Delete, InputAccessibility, InputEvent, InputState, MoveLeft, MoveRight};
use lapis_find::Query;
use lapis_model::{
    BestMatch, Error, HotMark, HotSearch, Load, Phase, SearchQuery, Song, SongId, Suggestion,
    Suggestions, Track,
};
use lapis_store::PastSearch;
use lapis_ui::metrics::{BAR_ROOM, TOP_BAR};
use lapis_ui::{
    ActiveTheme, Badge, BadgeTone, Cover, CoverArt, Glass, Ground, Grounded, Icon, IconName,
    SearchField, Skeleton, Wording, clipboard, close_menu, has_suggestions, on_suggestions_left,
    open_suggestions, text_width,
};

use super::History;
use super::own::{self, Few, Match, OwnSong, Reading};
use crate::app::keys::{PlayNext, SEARCH};
use crate::data::own_files::blocked;
use crate::data::{artwork, scripts};
use crate::links::{self, Link};
use crate::services::services;
use crate::shell::navigator::{self, Navigator};
use crate::shell::route::Route;
use crate::text;
use crate::things::Thing;
use crate::things::cards;
use crate::things::song_marks::{self, marked, names};
use crate::words;

const ID: &str = "search-panel";
/// Width of the focused field, which the panel is centered on.
const FIELD: f32 = 300.;
const WIDTH: f32 = 440.;
const RADIUS: f32 = 16.;
/// This much text on glass needs the window's color behind it.
const BACKING: f32 = 0.72;
/// How long the user has to pause typing before suggestions are requested.
const PAUSE: Duration = Duration::from_millis(150);
/// Trending searches change slowly.
const HOT_STAYS: Duration = Duration::from_secs(10 * 60);
const HOT: usize = 12;
const OWN: usize = 4;
const WORDS: usize = 6;
const DIRECT: usize = 4;
/// If more than `FAR` characters precede the first hit, the beginning is cut
/// off and only `BEFORE` of them are kept.
const FAR: usize = 20;
const BEFORE: usize = 12;
const CHIP: f32 = 28.;
const CHIP_SIDES: f32 = 12.;

/// An item that can be selected.
#[derive(Clone)]
enum Item {
    /// The link in [`Linked`].
    Link(Link),
    Past(PastSearch),
    Hot(Arc<str>),
    Word(Arc<str>),
    Open(Route),
    Song(OwnSong),
    /// Everything that was found in the user's own music.
    AllOwn,
}

impl Item {
    /// The text shown in the field while this item is selected.
    fn words(&self) -> Option<&Arc<str>> {
        match self {
            Self::Past(past) => Some(&past.words),
            Self::Hot(words) | Self::Word(words) => Some(words),
            Self::Link(_) | Self::Open(_) | Self::Song(_) | Self::AllOwn => None,
        }
    }

    fn is_past(&self) -> bool {
        matches!(self, Self::Past(_))
    }

    fn is_hot(&self) -> bool {
        matches!(self, Self::Hot(_))
    }
}

/// Where a link was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Field,
    /// The field, as a number that may be the ID of a song.
    Number,
    Clipboard,
}

/// A link to open directly.
struct Linked {
    link: Link,
    place: Place,
    /// The song, if the link leads to one. `None` in it means that it doesn't
    /// exist.
    song: Load<Option<Arc<Song>>>,
    _asking: Task<()>,
}

impl Linked {
    fn song(&self) -> Option<&Arc<Song>> {
        self.song.value()?.as_ref()
    }

    fn is_ready(&self) -> bool {
        matches!(self.link, Link::Page(_)) || self.song().is_some()
    }
}

/// The result of the last request for suggestions.
enum Found {
    Suggestions {
        typed: Arc<str>,
        /// The same, for highlighting it in the names.
        query: Rc<Query>,
        found: Suggestions,
    },
    Failed,
}

/// What was found in the user's own music.
struct Own {
    query: Rc<Query>,
    found: Few,
}

impl Own {
    fn items(&self) -> impl Iterator<Item = Item> {
        let items = self.found.items.iter().map(|found| match found {
            Match::Song(song) => Item::Song(song.clone()),
            Match::Thing(found) => Item::Open(thing(found).kind.route()),
        });
        items.chain(self.has_more().then_some(Item::AllOwn))
    }

    fn has_more(&self) -> bool {
        self.found.count > self.found.items.len()
    }

    /// The number of items.
    fn len(&self) -> usize {
        self.found.items.len() + usize::from(self.has_more())
    }

    fn has(&self, other: &BestMatch) -> bool {
        let kind = thing(other).kind;
        let mut items = self.found.items.iter();
        items.any(|it| matches!(it, Match::Thing(found) if thing(found).kind == kind))
    }
}

pub struct SearchPanel {
    field: Entity<InputState>,
    /// What the user typed. Moving through the items puts their words into the
    /// field; leaving them restores this.
    typed: SharedString,
    /// Whether the user has typed since the field got the focus.
    touched: bool,
    /// Whether the field had the focus when it was last drawn. It keeps the
    /// focus while another window is active, and its own events don't tell the
    /// two cases apart.
    is_in: bool,
    history: Entity<History>,
    hot: Load<Vec<HotSearch>>,
    hot_since: Option<Instant>,
    /// `None` while the user hasn't typed anything.
    found: Option<Found>,
    linked: Option<Linked>,
    /// `None` if nothing was found.
    own: Option<Own>,
    /// The words that were last searched for in the user's own music.
    own_words: Arc<str>,
    /// The running search. While there is one, the suggestions wait in `coming`,
    /// because its results go above them.
    finding: Option<Task<()>>,
    coming: Option<Found>,
    /// Kept only while the panel is open.
    reading: Option<Rc<Reading>>,
    /// The last link that was opened from the clipboard. It is no longer offered.
    used: Option<Link>,
    items: Vec<Item>,
    at: Option<usize>,
    /// Last position of the pointer. The selection follows the pointer only
    /// when it moves, not when the content under it changes.
    pointer: gpui::Point<Pixels>,
    /// Where the items were drawn.
    places: Rc<RefCell<Vec<Bounds<Pixels>>>>,
    /// Where the field was drawn.
    field_at: Rc<RefCell<Bounds<Pixels>>>,
    scroll: ScrollHandle,
    turns: usize,
    asking: [Task<()>; 2],
}

impl SearchPanel {
    pub fn new(
        field: &Entity<InputState>,
        navigator: &Entity<Navigator>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe_in(field, window, |this, _, event, window, cx| match event {
            InputEvent::Change => this.changed(window, cx),
            InputEvent::Focus | InputEvent::Blur | InputEvent::PressEnter { .. } => {}
        })
        .detach();
        cx.observe_in(field, window, |this, _, window, cx| this.look(window, cx))
            .detach();
        cx.observe_in(navigator, window, |this, navigator, window, cx| {
            let turns = navigator.read(cx).turns();
            if std::mem::replace(&mut this.turns, turns) != turns {
                this.leave(window, cx);
            }
        })
        .detach();
        on_suggestions_left(ID.into(), window, cx, Self::close).detach();
        let history = services(cx).searches.clone();
        cx.observe(&history, |this, _, cx| {
            this.collect(cx);
            cx.notify();
        })
        .detach();
        let this = Self {
            field: field.clone(),
            typed: SharedString::default(),
            touched: false,
            is_in: false,
            history,
            hot: Load::default(),
            hot_since: None,
            found: None,
            linked: None,
            own: None,
            own_words: "".into(),
            finding: None,
            coming: None,
            reading: None,
            used: None,
            items: Vec::new(),
            at: None,
            pointer: gpui::Point::default(),
            places: Rc::default(),
            field_at: Rc::default(),
            scroll: ScrollHandle::new(),
            turns: navigator.read(cx).turns(),
            asking: [Task::ready(()), Task::ready(())],
        };
        let page = navigator.read(cx).current().route;
        if let Route::Search(term) = page {
            let words = term.words();
            field.update(cx, |field, cx| field.set_value(&*words, window, cx));
        }
        this
    }

    fn is_open(&self, window: &Window, cx: &App) -> bool {
        has_suggestions(&ID.into(), window, cx)
    }

    // The field.

    /// Draws the field and handles its input for the panel.
    pub fn draw_field(
        this: &Entity<Self>,
        window: &Window,
        cx: &mut App,
    ) -> impl IntoElement + use<> {
        let is_in = this.read(cx).field.focus_handle(cx).is_focused(window);
        if this.read(cx).is_in != is_in {
            this.update(cx, |this, _| this.is_in = is_in);
            let this = this.clone();
            window.on_next_frame(move |window, cx| {
                this.update(cx, |this, cx| {
                    if is_in {
                        this.enter(window, cx);
                    } else {
                        this.left(window, cx);
                    }
                });
            });
        }
        if window.is_a11y_active() {
            this.update(cx, |this, cx| this.announce(window, cx));
        }
        let (field, at) = {
            let this = this.read(cx);
            (this.field.clone(), this.field_at.clone())
        };
        let (keys, pressed, gone) = (this.clone(), this.clone(), this.clone());
        let sideways = |right: bool| {
            let this = this.clone();
            move |window: &mut Window, cx: &mut App| {
                if this.update(cx, |this, cx| this.sideways(right, window, cx)) {
                    cx.stop_propagation();
                }
            }
        };
        let (left, right) = (sideways(false), sideways(true));
        let next = this.clone();
        div()
            .relative()
            .key_context(SEARCH)
            .capture_action(move |_: &PlayNext, window, cx| {
                if next.update(cx, |this, cx| this.play_next(window, cx)) {
                    cx.stop_propagation();
                }
            })
            .capture_key_down(move |event, window, cx| {
                keys.update(cx, |this, cx| this.key(event, window, cx));
            })
            .capture_action(move |_: &MoveLeft, window, cx| left(window, cx))
            .capture_action(move |_: &MoveRight, window, cx| right(window, cx))
            .capture_action(move |_: &Delete, window, cx| {
                if gone.update(cx, |this, cx| this.delete(window, cx)) {
                    cx.stop_propagation();
                }
            })
            .capture_any_mouse_down({
                let this = this.clone();
                move |_, window, cx| {
                    this.update(cx, |this, cx| {
                        if this.is_in && !this.is_open(window, cx) {
                            this.open(window, cx);
                        }
                    });
                }
            })
            // Clicking elsewhere takes the focus away, as in any other field.
            .on_mouse_down_out(move |event, window, cx| {
                pressed.update(cx, |this, cx| {
                    let is_inside =
                        this.is_open(window, cx) && this.scroll.bounds().contains(&event.position);
                    if !is_inside && this.field.focus_handle(cx).is_focused(window) {
                        window.blur(cx);
                    }
                });
            })
            .child(
                canvas(
                    move |bounds, _, _| *at.borrow_mut() = bounds,
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .child(SearchField::new("search", &field).glass())
    }

    /// Focuses the field, or opens the panel again if it already has the focus.
    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_in {
            return self.enter(window, cx);
        }
        self.field.update(cx, |field, cx| field.focus(window, cx));
    }

    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.typed = self.field.read(cx).value();
        self.touched = false;
        self.found = None;
        self.forget_own();
        self.reading = own::read(cx);
        self.look_for_link(cx);
        self.ask_for_hot(cx);
        self.open(window, cx);
        // On the next frame, because a click still places the cursor.
        let field = self.field.clone();
        window.on_next_frame(move |window, cx| {
            field.update(cx, |field, cx| field.select_all(window, cx));
        });
    }

    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.collect(cx);
        if self.is_open(window, cx) {
            return;
        }
        self.scroll.set_offset(point(px(0.), px(0.)));
        let mut at = *self.field_at.borrow();
        // The field may still be expanding.
        at.size.width = px(FIELD);
        let this = cx.entity();
        window.defer(cx, move |window, cx| {
            let glass = Glass::small(px(RADIUS)).backing(BACKING);
            open_suggestions(&ID.into(), at, glass, move |_, _| this.clone(), window, cx);
        });
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.choose(None, window, cx);
        self.reading = None;
        window.defer(cx, |window, cx| {
            if has_suggestions(&ID.into(), window, cx) {
                close_menu(window, cx);
            }
        });
    }

    pub fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.field.focus_handle(cx).is_focused(window) {
            window.blur(cx);
        }
        self.left(window, cx);
    }

    /// Without the focus, the field shows the search of the current page.
    fn left(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close(window, cx);
        self.at = None;
        self.linked = None;
        self.forget_own();
        self.asking[1] = Task::ready(());
        let page = navigator::installed(cx).map(|it| it.read(cx).current().route);
        let words = match page {
            Some(Route::Search(term)) => term.words(),
            _ => "".into(),
        };
        self.typed = SharedString::from(words);
        self.write(self.typed.clone(), window, cx);
    }

    fn write(&self, words: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.field.update(cx, |field, cx| {
            if field.value() != words {
                field.set_value(words, window, cx);
            }
        });
    }

    fn changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let field = self.field.read(cx);
        // Text that an input method is still composing isn't final.
        if field.is_composing() || !field.focus_handle(cx).is_focused(window) {
            return;
        }
        let words = field.value();
        if words == self.typed || self.has_chosen(&words) {
            return;
        }
        self.typed = words;
        self.touched = true;
        self.at = None;
        self.ask(true, window, cx);
        self.open(window, cx);
        cx.notify();
    }

    /// Whether the field shows the words of the selected item.
    fn has_chosen(&self, words: &str) -> bool {
        let chosen = self.at.and_then(|at| self.items.get(at)?.words());
        chosen.is_some_and(|it| **it == *words)
    }

    /// Searches the user's own music for the text of the field, even while an
    /// input method composes it, because pinyin already finds something.
    fn look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let field = self.field.read(cx);
        if !field.focus_handle(cx).is_focused(window) {
            return;
        }
        let words = super::typed(field).filter(|words| {
            let is_typed = self.touched || *words != self.typed;
            is_typed && !self.has_chosen(words)
        });
        if let Some(words) = words {
            self.find_own(&words, window, cx);
        }
    }

    // Loading.

    fn ask_for_hot(&mut self, cx: &mut Context<Self>) {
        let is_old = self.hot_since.is_none_or(|at| at.elapsed() > HOT_STAYS);
        let is_wanted = match self.hot.phase() {
            Phase::Idle | Phase::Failed(_) => true,
            Phase::Loading => false,
            Phase::Ready => is_old,
        };
        if !is_wanted {
            return;
        }
        self.hot.begin();
        let answer = services(cx).ask(|it| it.hot_searches());
        self.asking[0] = cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.hot_since = answer.is_ok().then(Instant::now);
                this.hot.finish(answer);
                this.collect(cx);
                cx.notify();
            });
        });
        cx.notify();
    }

    fn forget_own(&mut self) {
        self.own = None;
        self.own_words = "".into();
        self.finding = None;
        self.coming = None;
    }

    /// Searches the user's own music. The previous results stay visible in the
    /// meantime.
    fn find_own(&mut self, words: &str, window: &mut Window, cx: &mut Context<Self>) {
        let words = words.trim();
        if *words == *self.own_words {
            return;
        }
        self.own_words = words.into();
        self.reading = own::read(cx);
        let is_wanted = !words.is_empty() && Link::find(words).is_none();
        let Some(reading) = self.reading.clone().filter(|_| is_wanted) else {
            self.finding = None;
            return self.found_own(None, window, cx);
        };
        let found = reading.few(Query::new(words), OWN, cx);
        self.finding = Some(cx.spawn_in(window, async move |this, cx| {
            let (query, found) = found.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // This is the running task. Dropping it would cancel it.
                this.finding.take().into_iter().for_each(Task::detach);
                let own = Own {
                    query: Rc::new(query),
                    found,
                };
                this.found_own(Some(own).filter(|own| own.found.count > 0), window, cx);
            });
        }));
    }

    fn found_own(&mut self, own: Option<Own>, window: &mut Window, cx: &mut Context<Self>) {
        self.unselect(window, cx);
        self.own = own;
        self.scroll.set_offset(point(px(0.), px(0.)));
        if let Some(found) = self.coming.take() {
            self.show(found, window, cx);
        }
        self.collect(cx);
        cx.notify();
    }

    /// Shows the suggestions below what is already there.
    fn show(&mut self, mut found: Found, window: &mut Window, cx: &mut Context<Self>) {
        if let (Found::Suggestions { found, .. }, Some(own)) = (&mut found, &self.own) {
            found.direct.retain(|it| !own.has(it));
        }
        let before = self.before();
        if self.at.is_some_and(|at| at >= before) {
            self.unselect(window, cx);
        }
        self.found = Some(found);
        if self.own.is_none() {
            self.scroll.set_offset(point(px(0.), px(0.)));
        }
    }

    /// Clears the selection because other items replace the selected one. The field
    /// goes back to what the user typed, which is what Enter searches for.
    fn unselect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_chosen(&self.field.read(cx).value()) {
            self.write(self.typed.clone(), window, cx);
        }
        self.at = None;
    }

    /// Requests suggestions. The previous ones stay visible in the meantime.
    fn ask(&mut self, waits: bool, window: &mut Window, cx: &mut Context<Self>) {
        let words: Arc<str> = self.typed.trim().into();
        self.coming = None;
        self.look_for_link(cx);
        if words.is_empty() || self.has_only_link() {
            self.found = None;
            self.asking[1] = Task::ready(());
            self.collect(cx);
            return;
        }
        self.asking[1] = cx.spawn_in(window, async move |this, cx| {
            if waits {
                cx.background_executor().timer(PAUSE).await;
            }
            let Ok(answer) = this.update(cx, |_, cx| {
                services(cx).ask(|it| it.suggestions(words.clone()))
            }) else {
                return;
            };
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let found = match answer {
                    Ok(found) => Found::Suggestions {
                        query: Rc::new(Query::new(&words)),
                        typed: words,
                        found,
                    },
                    Err(error) => {
                        log::debug!("no suggestions: {error}");
                        Found::Failed
                    }
                };
                if this.finding.is_some() {
                    this.coming = Some(found);
                    return;
                }
                this.show(found, window, cx);
                this.collect(cx);
                cx.notify();
            });
        });
    }

    /// Looks for a link in the field, or in the clipboard while the user hasn't
    /// typed anything.
    fn look_for_link(&mut self, cx: &mut Context<Self>) {
        let words = self.typed.trim();
        let found = if !self.touched || words.is_empty() {
            let copied = clipboard::read(cx).and_then(|text| Link::find(&text));
            let new = copied.filter(|link| self.used != Some(*link));
            new.map(|link| (link, Place::Clipboard))
        } else if let Some(link) = Link::find(words) {
            Some((link, Place::Field))
        } else {
            links::typed_id(words).map(|id| (Link::Song(id), Place::Number))
        };
        let Some((link, place)) = found else {
            self.linked = None;
            return;
        };
        if let Some(linked) = &mut self.linked
            && linked.link == link
            && linked.song.error().is_none()
        {
            linked.place = place;
            return;
        }
        let mut song = Load::default();
        let asking = match link {
            Link::Song(id) => {
                song.begin();
                self.ask_for_song(id, place, cx)
            }
            Link::Page(_) => Task::ready(()),
        };
        self.linked = Some(Linked {
            link,
            place,
            song,
            _asking: asking,
        });
    }

    fn ask_for_song(&self, id: SongId, place: Place, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            if place == Place::Number {
                cx.background_executor().timer(PAUSE).await;
            }
            let Ok(answer) = this.update(cx, |_, cx| links::song(id, cx)) else {
                return;
            };
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                let Some(linked) = &mut this.linked else {
                    return;
                };
                linked.song.finish(answer);
                // The item was just added at the front, so the selection moves down.
                let chosen = this.at.is_some_and(|_| this.linked_item().is_some());
                this.at = this.at.map(|at| at + usize::from(chosen));
                this.collect(cx);
                cx.notify();
            });
        })
    }

    /// Whether the field contains a link, so that there is nothing to search for.
    fn has_only_link(&self) -> bool {
        let linked = self.linked.as_ref();
        linked.is_some_and(|linked| linked.place == Place::Field)
    }

    /// The item for the link. It comes before all others.
    fn linked_item(&self) -> Option<Item> {
        let linked = self.linked.as_ref().filter(|linked| linked.is_ready())?;
        Some(Item::Link(linked.link))
    }

    /// The number of items for the link.
    fn links(&self) -> usize {
        usize::from(self.linked_item().is_some())
    }

    /// The number of items before those of the search.
    fn before(&self) -> usize {
        self.links() + self.own.as_ref().map_or(0, Own::len)
    }

    /// Whether the search history and the trending searches are shown.
    fn is_idle(&self) -> bool {
        self.found.is_none() && self.own.is_none()
    }

    /// Where the search history is in the items.
    fn past_items(&self) -> Range<usize> {
        let before = self.before();
        let count = self.items.iter().filter(|item| item.is_past()).count();
        before..before + count
    }

    /// Collects the items in the order of keyboard navigation.
    fn collect(&mut self, cx: &App) {
        let linked = self.linked_item();
        let items = match &self.found {
            _ if self.has_only_link() => Vec::new(),
            None if self.own.is_some() => Vec::new(),
            None => {
                let past = self.past(cx).iter().cloned().map(Item::Past);
                let hot = self.hot.value().into_iter().flatten().take(HOT);
                past.chain(hot.map(|hot| Item::Hot(hot.words.clone())))
                    .collect()
            }
            Some(Found::Failed) => vec![Item::Open(Route::Local)],
            Some(Found::Suggestions { typed, found, .. }) => {
                let words = found.words.iter().take(WORDS);
                let words = words.map(|word| Item::Word(word.words.clone()));
                let direct = found.direct.iter().take(DIRECT);
                let direct = direct.map(|it| Item::Open(thing(it).kind.route()));
                let mut items: Vec<Item> = words.chain(direct).collect();
                if items.is_empty() {
                    items.push(Item::Word(typed.clone()));
                }
                items
            }
        };
        let own = self.own.iter().flat_map(Own::items);
        self.items = linked.into_iter().chain(own).chain(items).collect();
        self.at = self.at.filter(|at| *at < self.items.len());
        self.places
            .borrow_mut()
            .resize(self.items.len(), Bounds::default());
    }

    // Selecting.

    /// Handles the panel's keys before the field gets them.
    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        // Input methods use these keys too, and handle most of them before they
        // get here.
        if self.field.read(cx).is_composing() {
            if matches!(&*event.keystroke.key, "up" | "down" | "enter" | "escape") {
                cx.stop_propagation();
            }
            return;
        }
        let is_open = self.is_open(window, cx);
        match event.keystroke.key.as_str() {
            "escape" if is_open => self.close(window, cx),
            "up" | "down" if !is_open => self.open(window, cx),
            key @ ("up" | "down") => {
                let to = self.step(key == "down");
                self.choose(to, window, cx);
                self.reveal();
            }
            "enter" => match self.at.and_then(|at| self.items.get(at)).cloned() {
                Some(item) => self.run(item, window, cx),
                None if self.has_only_link() => {
                    if let Some(item) = self.linked_item() {
                        self.run(item, window, cx);
                    }
                }
                None => super::go(&self.typed.clone(), cx),
            },
            _ => return,
        }
        cx.stop_propagation();
    }

    /// Moves the selection left or right. The field has its own actions for
    /// these keys, so this returns whether the key was handled.
    pub fn sideways(&mut self, right: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(at) = self.at.filter(|_| self.is_open(window, cx)) else {
            return false;
        };
        let past = self.past_items();
        let hot = self.items.iter().filter(|item| item.is_hot()).count();
        let (range, by) = if past.contains(&at) {
            (past, 1)
        } else if self.items[at].is_hot() {
            (past.end..past.end + hot, hot.div_ceil(2))
        } else {
            return false;
        };
        let to = if right {
            at.checked_add(by)
        } else {
            at.checked_sub(by)
        };
        if let Some(to) = to.filter(|to| range.contains(to)) {
            self.choose(Some(to), window, cx);
            self.reveal();
        }
        true
    }

    pub fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let item = self.at.filter(|_| self.is_open(window, cx));
        let item = item.and_then(|at| self.items.get(at)).cloned();
        let Some(Item::Past(past)) = item else {
            return false;
        };
        self.forget(past, false, window, cx);
        true
    }

    /// The item below or above the selected one. The search history is laid out
    /// in lines, so there it is the nearest item in the next line.
    fn step(&self, down: bool) -> Option<usize> {
        let count = self.items.len();
        let past = self.past_items();
        let Some(at) = self.at else {
            return if down {
                (count > 0).then_some(0)
            } else {
                count.checked_sub(1)
            };
        };
        if past.contains(&at) {
            let places = self.places.borrow();
            return match in_next_line(&places[past.clone()], at - past.start, down) {
                Some(next) => Some(past.start + next),
                None if down => (past.end < count).then_some(past.end),
                None => past.start.checked_sub(1),
            };
        }
        let next = if down {
            at + 1
        } else {
            // Up from the first item after the history leads to its last item.
            at.checked_sub(1)?
        };
        (next < count).then_some(next)
    }

    fn choose(&mut self, at: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.at = at;
        let words = at.and_then(|at| self.items.get(at)?.words()).cloned();
        let words = words.map_or(self.typed.clone(), SharedString::from);
        if self.field.focus_handle(cx).is_focused(window) {
            self.write(words, window, cx);
        }
        cx.notify();
    }

    /// Selects the item under the pointer if the pointer has moved.
    fn point_at(
        &mut self,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if std::mem::replace(&mut self.pointer, position) == position {
            return;
        }
        let at = self
            .places
            .borrow()
            .iter()
            .position(|place| place.contains(&position));
        if at != self.at {
            self.at = at;
            // Hovering an item doesn't put its words into the field.
            self.write(self.typed.clone(), window, cx);
            cx.notify();
        }
    }

    /// Scrolls the selected item into view.
    fn reveal(&self) {
        let Some(at) = self.at else {
            return;
        };
        let place = self.places.borrow()[at];
        let room = self.scroll.bounds();
        let edge = px(8.);
        let by = if place.top() < room.top() + edge {
            room.top() + edge - place.top()
        } else if place.bottom() > room.bottom() - edge {
            room.bottom() - edge - place.bottom()
        } else {
            return;
        };
        let offset = self.scroll.offset();
        self.scroll.set_offset(point(offset.x, offset.y + by));
    }

    fn run(&mut self, item: Item, window: &mut Window, cx: &mut Context<Self>) {
        match &item {
            Item::Link(link) => {
                if self
                    .linked
                    .as_ref()
                    .is_some_and(|it| it.place == Place::Clipboard)
                {
                    self.used = Some(*link);
                }
                match link {
                    Link::Page(route) => navigator::go(*route, cx),
                    Link::Song(_) => {
                        let song = self.linked.as_ref().and_then(|it| it.song().cloned());
                        if let Some(song) = song {
                            links::play(song, cx);
                        }
                    }
                }
                self.leave(window, cx);
            }
            Item::Open(route) => {
                navigator::go(*route, cx);
                self.leave(window, cx);
            }
            Item::Song(song) => {
                song.play(cx);
                self.leave(window, cx);
            }
            Item::AllOwn => super::open_own(SearchQuery::new(self.own_words.clone()), cx),
            Item::Past(PastSearch { words, .. }) | Item::Hot(words) | Item::Word(words) => {
                super::open(SearchQuery::new(words.clone()), cx);
            }
        }
    }

    /// Adds the selected song to the queue. The panel stays open for more.
    /// Returns whether a song is selected.
    fn play_next(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        let at = self.at.filter(|_| self.is_open(window, cx));
        let Some(Item::Song(song)) = at.and_then(|at| self.items.get(at)) else {
            return false;
        };
        song.clone().play_next(cx);
        true
    }

    fn forget(
        &mut self,
        past: PastSearch,
        by_pointer: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.history
            .update(cx, |history, cx| history.remove(past, cx));
        self.collect(cx);
        let past = self.past_items();
        let next = self.at.filter(|at| past.contains(at));
        if by_pointer {
            self.at = next;
            self.write(self.typed.clone(), window, cx);
        } else {
            self.choose(next, window, cx);
        }
        cx.notify();
    }

    fn forget_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.history.update(cx, History::clear);
        self.at = None;
        self.write(self.typed.clone(), window, cx);
        self.collect(cx);
        cx.notify();
    }

    // Drawing.

    /// Makes an element a selectable item.
    fn item(&self, at: usize, element: gpui::Div, cx: &Context<Self>) -> gpui::Stateful<gpui::Div> {
        let places = self.places.clone();
        element
            .relative()
            .cursor_pointer()
            .id(at)
            .role(Role::ListBoxOption)
            .aria_label(self.name(at, cx).unwrap_or_default())
            .aria_position_in_set(at + 1)
            .aria_size_of_set(self.items.len())
            .aria_selected(self.at == Some(at))
            .child(
                canvas(
                    move |bounds, _, _| {
                        if let Some(place) = places.borrow_mut().get_mut(at) {
                            *place = bounds;
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(item) = this.items.get(at).cloned() {
                    this.run(item, window, cx);
                }
            }))
    }

    /// The background of a row.
    fn row_ground(&self, at: usize, cx: &App) -> Ground {
        let theme = cx.theme();
        let is_at = self.at == Some(at);
        Ground::new(theme.radius_md).rest(is_at.then_some(theme.pressed))
    }

    /// The name of an item for screen readers.
    fn name(&self, at: usize, cx: &App) -> Option<SharedString> {
        let item = self.items.get(at)?;
        if let Some(words) = item.words() {
            return Some(words.clone().into());
        }
        if let Item::Link(link) = item {
            let song = self.linked.as_ref().and_then(Linked::song);
            return Some(match (link, song) {
                (Link::Page(route), _) => text::search::open_link(route.place().1).into(),
                (Link::Song(_), Some(song)) => {
                    text::search::suggestion(&song.title, names(&song.artists)).into()
                }
                (Link::Song(_), None) => return None,
            });
        }
        if let Item::Song(own) = item {
            let details = format!("{}，{}", names(&own.song.artists), own.place());
            return Some(text::search::suggestion(&own.song.title, details).into());
        }
        let own = self.own.as_ref().filter(|_| at < self.before());
        let (query, found) = if let Some(own) = own {
            match own.found.items.get(at - self.links()) {
                Some(Match::Thing(found)) => (&own.query, found),
                _ => return Some(text::search::own_all(own.found.count).into()),
            }
        } else {
            let Some(Found::Suggestions { query, found, .. }) = &self.found else {
                return Some(text::search::in_local().into());
            };
            let words = self.before() + found.words.len().min(WORDS);
            (query, found.direct.get(at.checked_sub(words)?)?)
        };
        let (name, details, _) = describe(found, query, cx);
        Some(text::search::suggestion(name.text(), details.text()).into())
    }

    /// Tells screen readers that the field has a list, and which item is
    /// selected. Only the field can announce it, because it keeps the focus.
    fn announce(&self, window: &Window, cx: &mut App) {
        let chosen = self.at.and_then(|at| self.name(at, cx));
        let label = match chosen {
            Some(name) => {
                let (at, count) = (self.at.unwrap_or(0) + 1, self.items.len());
                text::search::chosen(name, at, count)
            }
            None => text::common::search().to_owned(),
        };
        let told = InputAccessibility::new(Some(Role::ComboBox))
            .with_label(Some(label.into()))
            .with_expanded(Some(self.is_open(window, cx)));
        self.field
            .update(cx, |field, _| field.set_accessibility(told));
    }

    fn past<'a>(&self, cx: &'a App) -> &'a [PastSearch] {
        self.history.read(cx).past().unwrap_or_default()
    }

    fn chips(&self, window: &Window, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let past = self.past(cx);
        if past.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let words = (self.before()..).zip(past).map(|(at, past)| {
            let is_at = self.at == Some(at);
            let label = SharedString::from(past.words.clone());
            let long = text_width(
                label.clone(),
                theme.text_small,
                FontWeight::NORMAL,
                window,
                cx,
            );
            let width = (long.ceil() + px(2. * CHIP_SIDES)).clamp(px(60.), px(200.));
            let label = div()
                .w_full()
                .flex()
                .justify_center()
                .child(div().min_w_0().truncate().child(label));
            let label = if is_at {
                // The cross covers the end of the word, so nothing moves when it
                // appears.
                let end = width - px(2. * CHIP_SIDES);
                let stop = |offset, alpha| MaskStop { offset, alpha };
                let mask = LinearMask::new(
                    point(end - px(18.), px(0.)),
                    point(end - px(6.), px(0.)),
                    &[stop(0., 1.), stop(1., 0.)],
                );
                with_effect(label, Effect::new().mask(mask)).into_any_element()
            } else {
                label.into_any_element()
            };
            let chip = div()
                .flex_none()
                .w(width)
                .h(px(CHIP))
                .px(px(CHIP_SIDES))
                .flex()
                .items_center()
                .rounded_full()
                .bg(theme.ink(if is_at { 0.16 } else { 0.07 }))
                .text_size(theme.text_small)
                .child(label);
            let past = past.clone();
            self.item(at, chip, cx).when(is_at, |chip| {
                let text = theme.text;
                // Not a regular button, because those take the focus.
                chip.child(
                    div()
                        .id("forget")
                        .group("forget")
                        .absolute()
                        .right(px(2.))
                        .top_0()
                        .w(px(20.))
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.forget(past.clone(), true, window, cx);
                        }))
                        .child(
                            Icon::new(IconName::X)
                                .size(px(12.))
                                .color(theme.text_secondary)
                                .hovered("forget", text),
                        ),
                )
            })
        });
        let clear = self
            .small_button("clear", text::common::clear(), cx)
            .mr(px(-8.))
            .on_click(cx.listener(|this, _, window, cx| this.forget_all(window, cx)));
        Some(
            div()
                .child(heading(
                    text::common::search_history(),
                    Some(clear.into_any_element()),
                    cx,
                ))
                .child(
                    div()
                        .px(px(10.))
                        .pt(px(2.))
                        .pb(px(4.))
                        .flex()
                        .flex_wrap()
                        .gap(px(6.))
                        .children(words.collect::<Vec<_>>()),
                ),
        )
    }

    fn small_button(
        &self,
        id: &'static str,
        label: &'static str,
        cx: &App,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = cx.theme();
        let (hover, text) = (theme.hover, theme.text);
        div()
            .id(id)
            .flex_none()
            .h(px(28.))
            .px(px(8.))
            .flex()
            .items_center()
            .rounded(theme.radius_md)
            .cursor_pointer()
            .text_size(theme.text_small)
            .font_weight(FontWeight::NORMAL)
            .text_color(theme.text_secondary)
            .hover(move |style| style.bg(hover).text_color(text))
            .child(label)
    }

    fn hot(&self, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let columns = |rows: Vec<AnyElement>| {
            let half = rows.len().div_ceil(2);
            let mut rows = rows.into_iter();
            div()
                .flex()
                .gap(px(4.))
                .children([0, 1].map(|_| {
                    let column: Vec<_> = rows.by_ref().take(half).collect();
                    div().flex_1().min_w_0().children(column)
                }))
                .into_any_element()
        };
        let line = || {
            div()
                .min_w_0()
                .h(px(34.))
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(10.))
        };
        if let Some(hot) = self.hot.value() {
            let before = self.past_items().end;
            let rows = hot.iter().take(HOT).enumerate().map(|(place, hot)| {
                let at = before + place;
                let color = if place < 3 {
                    theme.accent
                } else {
                    theme.text_tertiary
                };
                let mark = hot.mark.map(|mark| {
                    let (label, tone) = match mark {
                        HotMark::Hot => (text::search::mark_hot(), BadgeTone::Accent),
                        HotMark::Blazing => (text::search::mark_blazing(), BadgeTone::Accent),
                        HotMark::New => (text::search::mark_new(), BadgeTone::Neutral),
                        HotMark::Recommended => {
                            (text::search::mark_recommended(), BadgeTone::Neutral)
                        }
                        HotMark::Rising => (text::search::mark_rising(), BadgeTone::Neutral),
                        HotMark::Advert => (text::search::mark_advert(), BadgeTone::Line),
                    };
                    Badge::new(label).tone(tone)
                });
                let row = line()
                    .ground(self.row_ground(at, cx))
                    .child(
                        div()
                            .flex_none()
                            .w(px(16.))
                            .text_center()
                            .text_size(theme.text_small)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color)
                            .child((place + 1).to_string()),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(SharedString::from(hot.words.clone())),
                    )
                    .children(mark);
                self.item(at, row, cx).into_any_element()
            });
            return columns(rows.collect());
        }
        if let Phase::Failed(error) = self.hot.phase() {
            let (icon, said) = if is_offline(error) {
                (IconName::WifiOff, text::search::hot_no_network())
            } else {
                (IconName::CircleAlert, text::search::hot_not_loaded())
            };
            return self
                .trouble(icon, said, |this, _, cx| this.ask_for_hot(cx), cx)
                .into_any_element();
        }
        const LENGTHS: [f32; 5] = [0.62, 0.44, 0.7, 0.52, 0.36];
        let rows = (0..HOT).map(|place| {
            let bar = |bar: Skeleton| bar.h(px(10.)).rounded_full();
            line()
                .child(bar(Skeleton::new().flex_none().w(px(10.))).mx(px(3.)))
                .child(bar(
                    Skeleton::new().w(gpui::relative(LENGTHS[place % LENGTHS.len()]))
                ))
                .into_any_element()
        });
        columns(rows.collect())
    }

    fn trouble(
        &self,
        icon: IconName,
        said: &'static str,
        retry: fn(&mut Self, &mut Window, &mut Context<Self>),
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let again = self
            .small_button("retry", text::common::retry(), cx)
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.text)
            .on_click(cx.listener(move |this, _, window, cx| retry(this, window, cx)));
        div()
            .h(px(40.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(10.))
            .text_color(theme.text_secondary)
            .child(Icon::new(icon).size(px(15.)).color(theme.text_tertiary))
            .child(div().flex_1().min_w_0().child(said))
            .child(again)
    }

    /// A row that starts a search or opens a page.
    fn line(
        &self,
        at: usize,
        icon: IconName,
        words: AnyElement,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let row = div()
            .h(px(34.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(12.))
            .text_color(theme.text_secondary)
            .ground(self.row_ground(at, cx))
            .child(Icon::new(icon).size(px(14.)).color(theme.text_tertiary))
            .child(div().flex_1().min_w_0().truncate().child(words));
        self.item(at, row, cx)
    }

    fn direct(
        &self,
        at: usize,
        (query, found): (&Query, &BestMatch),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let of = thing(found);
        let art = cards::art(&of, px(40.), window, cx);
        let (name, details, is_round) = describe(found, query, cx);
        let name_hits = query.hits(name.text());
        let name = marked(name, name_hits, cx).into_any_element();
        let leads = small_icon(IconName::ChevronRight, cx).into_any_element();
        let details = details.into_any_element();
        self.picture_row(at, (art, is_round), (name, details), leads, cx)
    }

    /// A row with a picture, two lines of text and something at the end.
    fn picture_row(
        &self,
        at: usize,
        (art, is_round): (CoverArt, bool),
        (name, details): (AnyElement, AnyElement),
        end: AnyElement,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let radius = if is_round { px(20.) } else { theme.radius_sm };
        let row = div()
            .h(px(54.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(12.))
            .ground(self.row_ground(at, cx))
            .child(Cover::new(art, px(40.)).radius(radius))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .text_color(theme.text_secondary)
                    .child(div().truncate().font_weight(FontWeight::MEDIUM).child(name))
                    .child(div().truncate().text_size(theme.text_small).child(details)),
            )
            .child(end);
        self.item(at, row, cx)
    }

    /// The row of the link, if there is something to show.
    fn linked(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let linked = self.linked.as_ref()?;
        let is_alone = linked.place == Place::Field;
        let row = match (linked.link, linked.song.phase(), linked.song()) {
            (Link::Page(route), ..) => {
                let (icon, name) = route.place();
                let words = text::search::open_link(name).into_any_element();
                self.line(0, icon, words, cx).into_any_element()
            }
            (_, _, Some(song)) => self.linked_song(song, window, cx).into_any_element(),
            (_, Phase::Loading, _) if linked.place != Place::Number => {
                let bar = |width| Skeleton::new().w(px(width)).h(px(10.)).rounded_full();
                div()
                    .h(px(54.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(Skeleton::new().flex_none().size(px(40.)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(bar(160.))
                            .child(bar(90.)),
                    )
                    .into_any_element()
            }
            (_, Phase::Failed(error), _) if is_alone => {
                let (icon, said) = if is_offline(error) {
                    (IconName::WifiOff, text::common::network_lost())
                } else {
                    (IconName::CircleAlert, text::search::song_not_loaded())
                };
                let again = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                    this.ask(false, window, cx);
                };
                self.trouble(icon, said, again, cx).into_any_element()
            }
            (_, Phase::Ready, None) if is_alone => div()
                .h(px(40.))
                .px(px(10.))
                .flex()
                .items_center()
                .text_color(cx.theme().text_secondary)
                .child(text::search::no_such_song())
                .into_any_element(),
            _ => return None,
        };
        let title = match linked.place {
            Place::Field => return Some(row),
            Place::Number => text::search::song_by_id(),
            Place::Clipboard => text::search::copied_link(),
        };
        let block = div().mb(px(8.)).child(heading(title, None, cx)).child(row);
        Some(block.into_any_element())
    }

    fn linked_song(
        &self,
        song: &Arc<Song>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let album = &song.album;
        let art = artwork::cover(&album.artwork, artwork::seed(album), px(40.), window, cx);
        let title = div()
            .text_color(cx.theme().text)
            .child(song_marks::title(song, cx));
        let artists = names(&song.artists);
        let (icon, details) = match blocked(Track::Song(song.id), song, cx) {
            Some(why) => {
                let details = format!("{} · {artists}", words::blocked(why));
                (IconName::Ban, Wording::from(details))
            }
            None => (IconName::Play, artists.into()),
        };
        let names = (title.into_any_element(), details.into_any_element());
        let icon = small_icon(icon, cx).into_any_element();
        self.picture_row(0, (art, false), names, icon, cx)
    }

    /// The rows for the user's own music.
    fn own(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let own = self.own.as_ref()?;
        let (items, query) = (&own.found.items, own.query.clone());
        let rows: Vec<_> = (self.links()..)
            .zip(items)
            .map(|(at, found)| match found {
                Match::Song(song) => {
                    (self.own_song(at, song, &query, window, cx)).into_any_element()
                }
                Match::Thing(found) => {
                    (self.direct(at, (&query, found), window, cx)).into_any_element()
                }
            })
            .collect();
        let all = own.has_more().then(|| {
            let words = text::search::own_all(own.found.count).into_any_element();
            let at = self.links() + items.len();
            self.line(at, IconName::ListMusic, words, cx)
        });
        let block = div()
            .when(self.found.is_some(), |own| own.mb(px(8.)))
            .child(heading(text::search::own(), None, cx))
            .children(rows)
            .children(all);
        Some(block.into_any_element())
    }

    fn own_song(
        &self,
        at: usize,
        own: &OwnSong,
        query: &Query,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let song = &own.song;
        let album = &song.album;
        let art = artwork::cover(&album.artwork, artwork::seed(album), px(40.), window, cx);
        let title = marked(song_marks::title(song, cx), query.hits(&song.title), cx);
        let artists = names(&song.artists);
        let is_found = |text: &str| !query.hits(text).is_empty();
        let is_seen = is_found(&song.title) || is_found(&artists);
        let details = if !is_seen && is_found(&album.name) {
            // Otherwise it would not be clear why the song is here.
            format!("{artists} · {}", album.name).into()
        } else {
            artists
        };
        let hits = query.hits(&details);
        let details = marked(
            Wording::new(details, scripts::song(song, cx).artists),
            hits,
            cx,
        );
        let theme = cx.theme();
        let place = div()
            .flex_none()
            .max_w(px(130.))
            .truncate()
            .text_size(theme.text_small)
            .text_color(theme.text_tertiary)
            .child(own.place());
        let is_blocked = blocked(own.track, song, cx).is_some();
        let end = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(place)
            .children(is_blocked.then(|| small_icon(IconName::Ban, cx)));
        let names = (title.into_any_element(), details.into_any_element());
        self.picture_row(at, (art, false), names, end.into_any_element(), cx)
    }

    fn suggested(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (typed, query, found) = match &self.found {
            Some(Found::Suggestions {
                typed,
                query,
                found,
            }) => (typed.clone(), query.clone(), found.clone()),
            _ => {
                let local = text::search::in_local().into_any_element();
                let again = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                    this.ask(false, window, cx);
                };
                return div()
                    .child(self.trouble(IconName::WifiOff, text::search::offline(), again, cx))
                    .child(self.line(self.before(), IconName::HardDrive, local, cx))
                    .into_any_element();
            }
        };
        if found.words.is_empty() && found.direct.is_empty() {
            let words = text::search::for_words(typed).into_any_element();
            let line = self.line(self.before(), IconName::Search, words, cx);
            return line.into_any_element();
        }
        let words: Vec<_> = (self.before()..)
            .zip(found.words.iter().take(WORDS))
            .collect();
        let count = self.before() + words.len();
        let words: Vec<_> = words
            .into_iter()
            .map(|(at, word)| {
                let (words, hits) = nearby(word);
                let script = scripts::name(&word.words, cx);
                let words = marked(Wording::new(words, script), hits, cx).into_any_element();
                self.line(at, IconName::Search, words, cx)
            })
            .collect();
        let direct: Vec<_> = (found.direct.iter().take(DIRECT).enumerate())
            .map(|(place, found)| {
                self.direct(count + place, (&query, found), window, cx)
                    .into_any_element()
            })
            .collect();
        let direct = (!direct.is_empty()).then(|| {
            let is_below = !found.words.is_empty();
            div()
                .when(is_below, |direct| direct.mt(px(8.)))
                .child(heading(text::search::open_directly(), None, cx))
                .children(direct)
        });
        div().children(words).children(direct).into_any_element()
    }
}

impl Render for SearchPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let room = window.viewport_size().height - px(TOP_BAR + BAR_ROOM);
        let linked = self.linked(window, cx);
        let own = self.own(window, cx);
        let content = if self.has_only_link() {
            div().into_any_element()
        } else if self.found.is_some() {
            self.suggested(window, cx)
        } else if !self.is_idle() {
            div().into_any_element()
        } else {
            let past = self.chips(window, cx);
            let is_below = past.is_some();
            let hot = div()
                .when(is_below, |hot| hot.mt(px(8.)))
                .child(heading(text::search::hot(), None, cx))
                .child(self.hot(cx));
            div().children(past).child(hot).into_any_element()
        };
        div()
            .id(ID)
            .role(Role::ListBox)
            .aria_label(text::search::suggestions())
            .w(px(WIDTH))
            .max_h(room)
            .p(px(8.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            // Keeps the focus in the field when the panel is clicked.
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_mouse_down(MouseButton::Right, |_, window, _| window.prevent_default())
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                this.point_at(event.position, window, cx);
            }))
            .on_hover(cx.listener(|this, is_over: &bool, window, cx| {
                // Nothing counts as hovered while the keyboard is in use.
                if !is_over && this.at.is_some() && !window.last_input_was_keyboard() {
                    this.at = None;
                    this.write(this.typed.clone(), window, cx);
                    cx.notify();
                }
            }))
            .children(linked)
            .children(own)
            .child(content)
    }
}

fn is_offline(error: &Error) -> bool {
    error.kind == lapis_model::ErrorKind::Offline
}

fn heading(title: &'static str, tool: Option<AnyElement>, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    div()
        .h(px(30.))
        .px(px(10.))
        .flex()
        .items_center()
        .justify_between()
        .text_size(theme.text_small)
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.text_secondary)
        .child(title)
        .children(tool)
}

/// The nearest item in the line below or above.
fn in_next_line(places: &[Bounds<Pixels>], at: usize, down: bool) -> Option<usize> {
    let now = places[at];
    let ahead = |place: &Bounds<Pixels>| {
        if down {
            place.top() > now.top()
        } else {
            place.top() < now.top()
        }
    };
    let tops = places
        .iter()
        .filter(|place| ahead(place))
        .map(|it| it.top());
    let line = tops.min_by(|one, other| {
        let far = |top: &Pixels| (*top - now.top()).abs().as_f32();
        far(one).total_cmp(&far(other))
    })?;
    let middle = now.center().x;
    (0..places.len())
        .filter(|&place| places[place].top() == line)
        .min_by(|&one, &other| {
            let far = |place: usize| (places[place].center().x - middle).abs().as_f32();
            far(one).total_cmp(&far(other))
        })
}

/// Cuts off the beginning of long words so that the hit is visible.
fn nearby(word: &Suggestion) -> (String, Vec<std::ops::Range<usize>>) {
    let words = &*word.words;
    let is_sound = |hit: &std::ops::Range<usize>| words.get(hit.clone()).is_some();
    let hits: Vec<_> = word
        .hits
        .iter()
        .filter(|hit| is_sound(hit))
        .cloned()
        .collect();
    let before = hits.first().map_or("", |hit| &words[..hit.start]);
    let count = before.chars().count();
    if count <= FAR {
        return (words.to_owned(), hits);
    }
    let cut = before.char_indices().nth(count - BEFORE);
    let cut = cut.map_or(0, |(at, _)| at);
    const DOTS: &str = "…";
    let moved = |at: usize| at - cut + DOTS.len();
    let hits = hits
        .into_iter()
        .map(|hit| moved(hit.start)..moved(hit.end))
        .collect();
    (format!("{DOTS}{}", &words[cut..]), hits)
}

fn small_icon(icon: IconName, cx: &App) -> Icon {
    Icon::new(icon)
        .size(px(15.))
        .color(cx.theme().text_tertiary)
}

fn thing(found: &BestMatch) -> Thing {
    match found {
        BestMatch::Artist(artist) => Thing::from(artist),
        BestMatch::Album(album) => Thing::from(album),
        BestMatch::Playlist(playlist) => Thing::from(playlist),
        BestMatch::Podcast(podcast) => Thing::from(podcast),
    }
}

/// Returns its name, its details, and whether its picture is round.
pub fn describe(found: &BestMatch, query: &Query, cx: &App) -> (Wording, Wording, bool) {
    match found {
        BestMatch::Artist(artist) => {
            // If only the alternative name matches, show both.
            let other = artist.subtitle.as_ref();
            let other = other.filter(|it| !query.is_in([&*artist.name]) && query.is_in([&***it]));
            let name = match other {
                Some(other) => text::search::other_name(&artist.name, other).into(),
                None => thing(found).name(cx),
            };
            let details = match artist.album_count {
                0 => text::common::artist().into(),
                count => {
                    let albums = text::search::albums_of_artist(count);
                    format!("{} · {albums}", text::common::artist()).into()
                }
            };
            (name, details, true)
        }
        BestMatch::Album(album) => {
            let details = format!("{} · {}", text::common::album(), names(&album.artists));
            (thing(found).name(cx), details.into(), false)
        }
        BestMatch::Playlist(playlist) => {
            let details = match playlist.song_count {
                Some(count) => {
                    let songs = text::common::songs(count);
                    format!("{} · {songs}", text::common::playlist()).into()
                }
                None => text::common::playlist().into(),
            };
            (thing(found).name(cx), details, false)
        }
        BestMatch::Podcast(podcast) => {
            let episodes = text::common::episodes(podcast.episode_count);
            let details = format!("{} · {episodes}", text::common::podcast());
            (podcast.title.clone().into(), details.into(), false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hit_is_still_itself_once_the_words_before_it_are_cut() {
        let before = "一二三四五六七八九十".repeat(3);
        let words = format!("{before}北岛");
        let hit = before.len()..words.len();
        let (shown, hits) = nearby(&Suggestion {
            words: words.as_str().into(),
            hits: vec![hit],
        });
        assert!(shown.starts_with('…'));
        assert_eq!(&shown[hits[0].clone()], "北岛");
    }
}

#[cfg(all(test, feature = "devtools"))]
mod window_tests {
    use futures_lite::future::block_on;
    use gpui::{TestAppContext, VisualTestContext};
    use lapis_model::{Playability, PlaylistId, SongId, TrackEntry};

    use super::*;
    use crate::made_up;

    #[gpui::test]
    fn suggestions_do_not_disturb_the_own_songs_above_them(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let cx = made_up::shell(cx);
        made_up::until(cx, "the playlists", |cx| {
            let library = services(cx).library.read(cx);
            library.playlist(PlaylistId(2)).is_some()
        });
        let (answer, profile) = cx.read(|cx| {
            let services = services(cx);
            let answer = services.ask(|it| it.playlist(PlaylistId(2)));
            (answer, services.engine.profile())
        });
        // Only this song has the title, whatever else is loaded.
        let mut playlist = block_on(answer).unwrap();
        playlist.songs = lapis_fixtures::picks(SongId(9_000_000), 1).songs;
        let song = &mut playlist.songs[0];
        song.title = "Quartz Zeppelin".into();
        song.access.play = Playability::Playable;
        let song = song.clone();
        let entry = TrackEntry {
            song: song.id,
            ..playlist.entries[0]
        };
        playlist.entries = [entry].into();
        block_on(profile.cache_playlist(playlist)).unwrap();
        let panel = cx.read(|cx| {
            let super::super::Panel(panel) = cx.global();
            panel.clone()
        });

        cx.simulate_keystrokes("ctrl-k");
        cx.run_until_parked();
        cx.simulate_input(&song.title);
        made_up::until(cx, "the own songs", |cx| panel.read(cx).own.is_some());
        cx.simulate_keystrokes("down");
        let chosen = |cx: &App| {
            let panel = panel.read(cx);
            panel.at.and_then(|at| panel.items.get(at)).cloned()
        };
        let is_song = |cx: &App| matches!(chosen(cx), Some(Item::Song(own)) if own.track == Track::Song(song.id));
        assert!(cx.read(is_song));

        assert!(cx.read(|cx| panel.read(cx).found.is_none()));
        cx.executor().advance_clock(PAUSE);
        made_up::until(cx, "the suggestions", |cx| panel.read(cx).found.is_some());
        assert!(cx.read(is_song));
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let playing = |cx: &App| services(cx).playback.read(cx).track();
        made_up::until(cx, "the song", |cx| {
            playing(cx) == Some(Track::Song(song.id))
        });
        assert!(cx.read(|cx| panel.read(cx).reading.is_none()));
    }

    #[gpui::test]
    fn the_field_shows_what_enter_searches_for(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let cx = made_up::shell(cx);
        let history = cx.read(|cx| services(cx).searches.clone());
        history.update(cx, |history, cx| history.add("quartz", cx));
        let panel = cx.read(|cx| {
            let super::super::Panel(panel) = cx.global();
            panel.clone()
        });
        let field = |cx: &App| panel.read(cx).field.read(cx).value();
        cx.simulate_keystrokes("ctrl-k");
        cx.run_until_parked();
        cx.simulate_input("zzxq");
        made_up::until(cx, "the own music", |cx| panel.read(cx).finding.is_none());
        cx.simulate_keystrokes("down");
        assert_eq!(cx.read(field), "quartz");
        // The suggestions replace the search history.
        cx.executor().advance_clock(PAUSE);
        made_up::until(cx, "the suggestions", |cx| panel.read(cx).found.is_some());
        assert_eq!(cx.read(field), "zzxq");
    }

    /// Closes like the panel and counts how often it did.
    struct Beside(usize);

    impl Beside {
        fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
            self.0 += 1;
            close_menu(window, cx);
        }
    }

    impl Render for Beside {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    #[gpui::test]
    fn only_going_to_another_window_closes_it(cx: &mut TestAppContext) {
        cx.update(|cx| lapis_ui::init(cx, lapis_ui::Looks::default()));
        let (view, cx) = cx.add_window_view(|window, cx| {
            on_suggestions_left(ID.into(), window, cx, Beside::close).detach();
            Beside(0)
        });
        let activate = |cx: &mut VisualTestContext| {
            cx.update(|window, _| window.activate_window());
            cx.run_until_parked();
        };
        let open = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                let look = Glass::small(px(RADIUS)).backing(BACKING);
                open_suggestions(
                    &ID.into(),
                    Bounds::default(),
                    look,
                    |_, _| div(),
                    window,
                    cx,
                );
            });
        };
        let is_open = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| has_suggestions(&ID.into(), window, cx))
        };

        // Opened in a background window that becomes active only for a moment.
        cx.deactivate_window();
        open(cx);
        activate(cx);
        cx.deactivate_window();
        assert!(is_open(cx));

        activate(cx);
        open(cx);
        cx.deactivate_window();
        assert!(!is_open(cx));
        assert_eq!(view.read_with(cx, |it, _| it.0), 1);
    }
}
