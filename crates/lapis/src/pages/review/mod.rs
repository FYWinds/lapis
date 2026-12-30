//! Reviewing a playlist: its songs are shown and played one at a time, and the
//! user decides what happens to each. See [`reviews`](crate::data::reviews) for the
//! decisions.

mod card;
mod changes;
#[cfg(all(test, feature = "devtools"))]
mod tests;

use std::time::{Duration, Instant};

use gpui::{
    App, Context, Entity, FocusHandle, IntoElement, KeyUpEvent, Keystroke, Render, SharedString,
    Subscription, Task, Window, prelude::*, px,
};
use lapis_model::{Phase, PlayState, PlaylistId, PlaylistKind, SongId, Track};
use lapis_player::{Preview, PreviewStart, PreviewState};
use lapis_store::Verdict;
use lapis_ui::{
    ComponentMeta, ComponentUse, IconName, ListHeader, MenuItem, Message, PageFrame, PageHeader,
    PageScroll, component_meta,
};

use crate::data::artwork;
use crate::data::asked::Stale;
use crate::data::choruses::TOGETHER;
use crate::data::own_files::blocked;
use crate::data::reviews::{Review, review};
use crate::pages::common;
use crate::pages::listing::{self, Listing};
use crate::playing::preview;
use crate::services::services;
use crate::shell::navigator::{self, HEADLINE_COVER, Headline, Page};
use crate::shell::route::Route;
use crate::song_list;
use crate::text::review as text;
use crate::words;

static META: ComponentMeta = component_meta!("ReviewPage");

/// There is one digit key for each playlist that songs can be added to.
const TARGETS: usize = 9;
/// Number of songs to load ahead.
const AHEAD: usize = 20;
/// A key that is held down repeats faster than this. If the window loses the
/// focus, the release of the key is missed.
const REPEAT: Duration = Duration::from_secs(1);

/// The menu item that opens the review of a playlist.
pub fn item(id: PlaylistId) -> MenuItem {
    MenuItem::new(text::name())
        .icon(IconName::Headphones)
        .on_select(move |_, cx| navigator::go(Route::Review(id), cx))
}

/// Whether the songs of this kind of playlist can be reviewed.
pub fn is_possible(kind: PlaylistKind) -> bool {
    matches!(kind, PlaylistKind::Own | PlaylistKind::Liked)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    Songs,
    Changes,
}

/// The current song while it plays.
struct Sound {
    preview: Preview,
    _following: Task<()>,
    /// Updates the time.
    _ticking: Task<()>,
}

pub struct ReviewPage {
    id: PlaylistId,
    review: Entity<Review>,
    /// Whether the first song or the changes have been shown.
    has_begun: bool,
    current: Option<SongId>,
    /// The songs shown before the current one.
    trail: Vec<SongId>,
    view: View,
    /// When the current song or view appeared.
    came: Option<Instant>,

    sound: Option<Sound>,
    /// Play the current song once it is loaded.
    is_awaited: bool,
    /// Why the current song could not be played.
    trouble: Option<SharedString>,
    /// Playback was paused for this page, and continues after it.
    holds_playback: bool,

    listing: Listing,
    /// The changes in `listing`.
    listed: Vec<(SongId, Verdict)>,

    focus: FocusHandle,
    /// The key that is held down.
    held: Option<(String, Instant)>,
    /// Whether the page is on screen.
    is_here: bool,
    following: Option<Subscription>,
    scroll: PageScroll,
    _keys: Subscription,
}

impl ReviewPage {
    pub fn new(id: PlaylistId, cx: &mut Context<Self>) -> Self {
        let review = review(id, cx);
        cx.observe(&review, |this, _, cx| this.look(cx)).detach();
        let asked = review.read(cx).asked().clone();
        cx.subscribe(&asked, |_, _, Stale(error), cx| common::stale(error, cx))
            .detach();
        let (songs, library, arrangement, playback) = {
            let services = services(cx);
            (
                services.songs.clone(),
                services.library.clone(),
                services.arrangement.clone(),
                services.playback.clone(),
            )
        };
        cx.observe(&songs, |this, _, cx| {
            if this.is_awaited {
                this.play(false, cx);
            }
            cx.notify();
        })
        .detach();
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        cx.observe(&arrangement, |_, _, cx| cx.notify()).detach();
        cx.observe(&playback, |this, _, cx| {
            // Started by the user, who decides about it from now on.
            if this.holds_playback && plays_queue(cx) {
                this.holds_playback = false;
            }
        })
        .detach();
        cx.on_release(|this, cx| {
            if this.shows_changes() {
                this.review.update(cx, |review, _| review.is_shown = false);
            }
        })
        .detach();
        let this = cx.entity().downgrade();
        cx.defer(move |cx| {
            // The review may have been loaded for another page.
            let _ = this.update(cx, Self::look);
        });
        let this = cx.entity().downgrade();
        // Before the shortcuts of the app, which use the same keys.
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            let is_ours = this.update(cx, |this, cx| {
                this.is_here
                    && !song_list::is_elsewhere(window, cx)
                    && this.key(&event.keystroke, window, cx)
            });
            if is_ours.unwrap_or(false) {
                cx.stop_propagation();
            }
        });
        let scroll = PageScroll::new();
        Self {
            id,
            review,
            has_begun: false,
            current: None,
            trail: Vec::new(),
            view: View::Songs,
            came: None,
            sound: None,
            is_awaited: false,
            trouble: None,
            holds_playback: false,
            listing: Listing::new(&scroll),
            listed: Vec::new(),
            focus: cx.focus_handle(),
            held: None,
            is_here: false,
            following: None,
            scroll,
            _keys: keys,
        }
    }

    /// Called when the review changes.
    fn look(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let review = self.review.read(cx);
        let Some(playlist) = review.playlist() else {
            return;
        };
        if !is_possible(playlist.summary.kind) {
            // After another account was signed in.
            let playlist = Route::Playlist(self.id);
            return navigator::replace(Route::Review(self.id), playlist, cx);
        }
        let has_changes = review.progress().is_some() || review.failures() > 0;
        if !std::mem::replace(&mut self.has_begun, true) && has_changes {
            return self.list_changes(cx);
        }
        match self.view {
            View::Songs if self.place(cx).is_none() => self.go_on(cx),
            View::Songs => {}
            View::Changes => self.refresh(cx),
        }
    }

    /// Position of the current song in the playlist.
    fn place(&self, cx: &App) -> Option<usize> {
        place_of(self.current?, self.review.read(cx))
    }

    /// The other songs without a verdict, beginning after the current one.
    fn open_songs<'a>(&self, cx: &'a App) -> impl Iterator<Item = SongId> + use<'a> {
        let review = self.review.read(cx);
        let entries = review.entries();
        let (before, after) = match self.place(cx) {
            Some(place) => (&entries[..place], &entries[place + 1..]),
            None => (&entries[..0], entries),
        };
        let songs = after.iter().chain(before).map(|entry| entry.song);
        songs.filter(|song| review.verdict(*song).is_none())
    }

    // Decisions.

    fn decide(&mut self, verdict: Verdict, cx: &mut Context<Self>) {
        if let Some(song) = self.current {
            let review = self.review.clone();
            review.update(cx, |review, cx| review.decide(&[song], verdict, cx));
            self.go_on(cx);
        }
    }

    /// Shows the next song without a verdict, or the changes after the last one.
    fn go_on(&mut self, cx: &mut Context<Self>) {
        self.trail.extend(self.current);
        let next = self.open_songs(cx).next();
        match next {
            Some(song) => self.show(song, cx),
            None => self.list_changes(cx),
        }
    }

    /// The song to go back to.
    fn previous(&self, cx: &App) -> Option<SongId> {
        let review = self.review.read(cx);
        let shown = self.trail.iter().rev().copied();
        // At the start, that is the last one from the time before.
        let before = || {
            let place = self.place(cx)?.checked_sub(1)?;
            Some(review.entries()[place].song)
        };
        let mut shown = shown.filter(|song| place_of(*song, review).is_some());
        shown.next().or_else(before)
    }

    fn go_back(&mut self, cx: &mut Context<Self>) {
        if let Some(song) = self.previous(cx) {
            let at = self.trail.iter().rposition(|shown| *shown == song);
            self.trail.truncate(at.unwrap_or(0));
            self.show(song, cx);
        }
    }

    fn show(&mut self, song: SongId, cx: &mut Context<Self>) {
        self.turn_to(View::Songs, cx);
        self.current = Some(song);
        let ahead: Vec<_> = std::iter::once(song)
            .chain(self.open_songs(cx).take(AHEAD))
            .collect();
        let songs = services(cx).songs.clone();
        songs.update(cx, |songs, cx| songs.want(ahead.into_iter(), cx));
        self.play(false, cx);
    }

    fn turn_to(&mut self, view: View, cx: &mut Context<Self>) {
        self.came = Some(Instant::now());
        if self.view != view {
            self.view = view;
            self.scroll.jump(px(0.));
            self.tell_shown(cx);
        }
        cx.notify();
    }

    fn shows_changes(&self) -> bool {
        self.is_here && self.view == View::Changes
    }

    fn tell_shown(&self, cx: &mut Context<Self>) {
        let is_shown = self.shows_changes();
        (self.review).update(cx, |review, _| review.is_shown = is_shown);
    }

    /// Goes to the list of changes, or back to the playlist if there are none.
    fn finish(&mut self, cx: &mut Context<Self>) {
        if self.review.read(cx).changes().is_empty() {
            self.leave(cx);
        } else {
            self.trail.extend(self.current);
            self.list_changes(cx);
        }
    }

    fn leave(&self, cx: &mut Context<Self>) {
        let playlist = Route::Playlist(self.id);
        match navigator::installed(cx) {
            Some(navigator) if navigator.read(cx).comes_from(playlist) => {
                navigator.update(cx, |navigator, cx| navigator.go_back(cx));
            }
            _ => navigator::go(playlist, cx),
        }
    }

    /// Continues with the songs after the list of changes.
    fn resume(&mut self, cx: &mut Context<Self>) {
        let review = self.review.read(cx);
        let is_open =
            |song: &SongId| place_of(*song, review).is_some() && review.verdict(*song).is_none();
        let song = self.current.filter(is_open);
        if let Some(song) = song.or_else(|| self.open_songs(cx).next()) {
            self.trail.retain(|shown| *shown != song);
            self.show(song, cx);
        }
    }

    /// Begins from the first song. Only offered when there are no changes left.
    fn restart(&mut self, cx: &mut Context<Self>) {
        self.review.update(cx, Review::restart);
        self.trail.clear();
        self.current = None;
        self.resume(cx);
    }

    // Playback.

    fn play(&mut self, from_start: bool, cx: &mut Context<Self>) {
        (self.sound, self.trouble) = (None, None);
        self.is_awaited = false;
        cx.notify();
        let Some(id) = self.current.filter(|_| self.is_here) else {
            return;
        };
        let track = Track::Song(id);
        let app = services(cx);
        let Some(song) = app.songs.read(cx).shown(id) else {
            self.is_awaited = true;
            return;
        };
        if blocked(track, &song, cx).is_some() {
            return;
        }
        if plays_queue(cx) {
            app.engine.player().pause();
            self.holds_playback = true;
        }
        let start = if from_start {
            PreviewStart::Beginning
        } else {
            let next = |cx: &App| self.open_songs(cx).take(TOGETHER).collect();
            preview::chorus(id, next, cx)
        };
        let preview = services(cx).engine.player().preview(track, start);
        let mut changes = preview.watch();
        let following = cx.spawn(async move |this, cx| {
            while changes.changed().await {
                if this.update(cx, Self::follow).is_err() {
                    return;
                }
            }
        });
        let ticking = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
                let tick = |this: &mut Self, cx: &mut Context<Self>| {
                    if this.is_playing() {
                        cx.notify();
                    }
                };
                if this.update(cx, tick).is_err() {
                    return;
                }
            }
        });
        self.sound = Some(Sound {
            preview,
            _following: following,
            _ticking: ticking,
        });
    }

    fn state(&self) -> Option<PreviewState> {
        Some(self.sound.as_ref()?.preview.state())
    }

    fn is_playing(&self) -> bool {
        self.state() == Some(PreviewState::Playing)
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        match self.state() {
            Some(PreviewState::Playing) => {
                if let Some(next) = self.open_songs(cx).next() {
                    let player = services(cx).engine.player();
                    player.prepare_preview(Track::Song(next));
                }
            }
            Some(PreviewState::Failed(error)) => {
                self.trouble = Some(words::trouble(&error));
                self.sound = None;
            }
            // The user plays something else.
            Some(PreviewState::Replaced) => {
                self.holds_playback = false;
                self.sound = None;
            }
            _ => {}
        }
    }

    fn toggle(&mut self, cx: &mut Context<Self>) {
        match (&self.sound, self.state()) {
            (Some(sound), Some(PreviewState::Paused)) => sound.preview.set_paused(false),
            (Some(sound), Some(PreviewState::Playing | PreviewState::Loading)) => {
                sound.preview.set_paused(true);
            }
            (_, Some(PreviewState::Ended)) => self.play(true, cx),
            _ => self.play(false, cx),
        }
    }

    fn play_from_start(&mut self, cx: &mut Context<Self>) {
        match &self.sound {
            Some(sound) if !sound.preview.state().is_over() => {
                sound.preview.seek(Duration::ZERO);
                sound.preview.set_paused(false);
            }
            _ => self.play(true, cx),
        }
    }

    /// Ends the sound of this page, and continues with what was playing before.
    fn silence(&mut self, cx: &mut Context<Self>) {
        self.sound = None;
        self.is_awaited = false;
        if std::mem::take(&mut self.holds_playback) {
            services(cx).engine.player().resume();
        }
        cx.notify();
    }

    fn follow_pages(&mut self, cx: &mut Context<Self>) {
        if self.following.is_none()
            && let Some(navigator) = navigator::installed(cx)
        {
            self.following = Some(cx.observe(&navigator, |this, navigator, cx| {
                let is_here = navigator.read(cx).current().scroll == this.scroll;
                this.set_here(is_here, cx);
            }));
            self.set_here(true, cx);
        }
    }

    fn set_here(&mut self, is_here: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.is_here, is_here) == is_here {
            return;
        }
        self.tell_shown(cx);
        if !is_here {
            self.silence(cx);
        } else if self.view == View::Songs {
            self.play(false, cx);
        }
    }

    // Keys.

    /// Returns whether the key has a function here.
    fn key(&mut self, key: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let now = cx.background_executor().now();
        if let Some((held, at)) = &mut self.held
            && *held == key.key
            && now - *at < REPEAT
        {
            // Its first press may have changed the view.
            *at = now;
            return true;
        }
        if self.view != View::Songs || self.current.is_none() || key.modifiers.modified() {
            return false;
        }
        let digit = key.key.parse::<usize>().ok().filter(|digit| *digit > 0);
        let is_ours = ["right", "delete", "left", "down", "up", "space", "escape"]
            .contains(&key.key.as_str());
        if digit.is_none() && !is_ours {
            return false;
        }
        // The release only arrives here if the focus is in the page.
        if !self.focus.contains_focused(window, cx) {
            self.focus.focus(window, cx);
        }
        self.held = Some((key.key.clone(), now));
        match key.key.as_str() {
            "right" => self.decide(Verdict::Keep, cx),
            "delete" => self.decide(Verdict::Remove, cx),
            "left" => self.go_back(cx),
            "down" => self.go_on(cx),
            "up" => self.play_from_start(cx),
            "space" => self.toggle(cx),
            "escape" => self.finish(cx),
            _ => {
                let target = digit.and_then(|digit| self.targets(cx).into_iter().nth(digit - 1));
                if let Some(target) = target {
                    self.decide(Verdict::Add(target.id), cx);
                }
            }
        }
        true
    }

    // Rendering.

    fn header(&self, cx: &App) -> ListHeader {
        let header = ListHeader::new("title", &self.scroll, text::name());
        match self.review.read(cx).playlist() {
            Some(playlist) => header.fact(playlist.summary.title.clone()),
            None => header,
        }
    }
}

fn place_of(song: SongId, review: &Review) -> Option<usize> {
    review.entries().iter().position(|entry| entry.song == song)
}

/// Whether the queue is playing, or about to.
fn plays_queue(cx: &App) -> bool {
    let snapshot = services(cx).engine.player().snapshot();
    matches!(snapshot.state, PlayState::Playing | PlayState::Loading)
}

impl Page for ReviewPage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn headline(this: &Entity<Self>, window: &mut Window, cx: &mut App) -> Option<Headline> {
        let review = this.read(cx).review.read(cx);
        let summary = &review.playlist()?.summary;
        let (picture, id) = (summary.artwork.clone(), summary.id.0);
        let cover = artwork::cover(&picture, id, px(HEADLINE_COVER), window, cx);
        Some(listing::headline(text::name(), cover, None, cx))
    }
}

impl Render for ReviewPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_pages(cx);
        let mut frame = PageFrame::new(("review", self.id.0), &self.scroll);
        let review = self.review.read(cx);
        let is_empty = review.entries().is_empty() && review.changes().is_empty();
        let page = if let Some(playlist) = review.playlist().cloned() {
            let (picture, id) = (&playlist.summary.artwork, playlist.summary.id.0);
            // The tint is only known once the cover is loaded.
            artwork::cover(picture, id, px(HEADLINE_COVER), window, cx);
            frame = frame.tint(artwork::tint(picture, id, cx));
            match self.view {
                _ if is_empty && self.review.read(cx).applied() == 0 => {
                    let empty = Message::new(IconName::ListMusic, text::empty()).page();
                    frame.child(empty.action(common::back(text::to_playlist())))
                }
                View::Songs => frame.child(self.card(window, cx)),
                View::Changes => self.changes_page(frame, window, cx),
            }
        } else {
            let asked = review.asked().clone();
            match asked.read(cx).load().phase() {
                Phase::Failed(error) => {
                    let error = error.clone();
                    frame.child(common::failure(&error, move |_, cx| {
                        asked.update(cx, |asked, cx| asked.again(cx));
                    }))
                }
                _ => frame.child(PageHeader::loading(window, cx)),
            }
        };
        let page = gpui::div()
            .size_full()
            .track_focus(&self.focus)
            .on_key_up(cx.listener(|this, event: &KeyUpEvent, _, _| {
                this.held.take_if(|(held, _)| *held == event.keystroke.key);
            }))
            .child(page);
        ComponentUse::new(&META).tag(page)
    }
}
