//! The results in the user's own music.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::Hash;
use std::rc::Rc;
use std::time::Duration;

use gpui::{AnyElement, Context, SharedString, Task, Window, div, prelude::*, px};
use lapis_find::Query;
use lapis_model::{BestMatch, Origin, Track};
use lapis_player::queue::Source;
use lapis_ui::{Button, Card, CardGrid, CardShape, IconName, Message, Section, TrackColumn};

use super::body::TABS_HEIGHT;
use super::found::Found;
use super::{SearchPage, Tab, best, source};
use crate::search::{self, OwnSong, Term};
use crate::shell::navigator;
use crate::shell::route::Route;
use crate::song_list::{Entry, ListSpec, Moves, SongList};
use crate::text;
use crate::things::{Kind, cards};

/// The matches that are not songs, with the text below their names.
type Things = Rc<[(BestMatch, SharedString)]>;

/// Changes often come together, for example while the library is loading.
pub(super) const TOGETHER: Duration = Duration::from_millis(500);

/// What was found in the user's own music.
#[derive(Default)]
pub(super) struct Own {
    things: Things,
    songs: Vec<OwnSong>,
    /// Where the songs are, for the rows.
    places: Rc<RefCell<HashMap<Track, SharedString>>>,
    /// The latest results are different, but showing them would have moved what
    /// the user was looking at.
    is_behind: bool,
}

impl Own {
    pub fn len(&self) -> usize {
        self.things.len() + self.songs.len()
    }

    #[cfg(all(test, feature = "devtools"))]
    pub fn songs(&self) -> impl Iterator<Item = Track> {
        self.songs.iter().map(|own| own.track)
    }
}

/// Why the user's own music is searched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Why {
    /// The user started the search.
    Asked,
    /// The user went back or forward to it.
    Returned,
    /// The music has changed.
    Changed,
}

/// The new items, but with everything from `old` still at the same position.
fn in_place<T: Clone, K: Eq + Hash>(old: &[T], new: Vec<T>, key: impl Fn(&T) -> K) -> Vec<T> {
    let mut rest: HashMap<K, T> = new.iter().map(|it| (key(it), it.clone())).collect();
    let stays = |it: &T| rest.remove(&key(it)).unwrap_or_else(|| it.clone());
    let mut all: Vec<T> = old.iter().map(stays).collect();
    all.extend(new.into_iter().filter(|it| rest.contains_key(&key(it))));
    all
}

fn kind_of((thing, _): &(BestMatch, SharedString)) -> Kind {
    best::thing(thing).kind
}

/// Told apart from the results of the service, which have the same name.
fn own_source(term: Term) -> Source {
    Source {
        origin: Origin::OwnSearch,
        ..source(term)
    }
}

impl SearchPage {
    /// Searches the user's own music. Nothing is requested for this.
    pub(super) fn find_own(&mut self, term: Term, why: Why, cx: &mut Context<Self>) {
        let Some(reading) = search::read_own(cx) else {
            return;
        };
        let own = reading.all(Query::new(&term.words()), cx);
        let finding = cx.spawn(async move |this, cx| {
            let (query, own) = own.await;
            let _ = this.update(cx, |this, cx| {
                this.list_own(term, why, &query, own, cx);
                this.settle(cx);
            });
        });
        if let Some(found) = self.found.get_mut(&term) {
            found.finding_own = finding;
        }
    }

    /// Searches again soon after a change. Without the page on screen, it is
    /// enough to do so when the user comes back.
    pub(super) fn own_changed(&mut self, cx: &mut Context<Self>) {
        if self.own_changing.is_some() || !navigator::is_at(Route::Search(self.term), cx) {
            return;
        }
        self.own_changing = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TOGETHER).await;
            let _ = this.update(cx, |this, cx| {
                // This is the running task. Dropping it would cancel it.
                this.own_changing.take().into_iter().for_each(Task::detach);
                this.find_own(this.term, Why::Changed, cx);
            });
        }));
    }

    /// Shows the results that had to wait while the user was looking.
    pub(super) fn catch_up_on_own(&mut self, cx: &mut Context<Self>) {
        let own = self.found.get(&self.term).and_then(|it| it.own.as_ref());
        if own.is_some_and(|own| own.is_behind) {
            self.find_own(self.term, Why::Changed, cx);
        }
    }

    fn list_own(
        &mut self,
        term: Term,
        why: Why,
        query: &Query,
        new: search::AllOwn,
        cx: &mut Context<Self>,
    ) {
        let is_on_screen = self.tab == Tab::Own
            && (term, term) == (self.term, self.shown)
            && navigator::is_at(Route::Search(term), cx);
        let Some(found) = self.found.get_mut(&term) else {
            return;
        };
        let own = found.own.get_or_insert_default();
        let list = found.own_list.songs().cloned();
        let is_in = |is: fn(&SongList) -> bool| list.as_ref().is_some_and(|it| is(it.read(cx)));
        // Nothing may move while the user is about to click or select something.
        let stays = is_on_screen
            && match why {
                Why::Asked => false,
                Why::Returned => is_in(SongList::is_in_use),
                Why::Changed => true,
            };
        let things = new.things.into_iter().map(|it| {
            let details = search::describe(&it, query, cx).1.text().clone();
            (it, details)
        });
        let (mut things, mut songs): (Vec<_>, _) = (things.collect(), new.songs);
        own.is_behind = false;
        if stays {
            let kinds: Vec<Kind> = things.iter().map(kind_of).collect();
            let tracks: Vec<Track> = songs.iter().map(|it| it.track).collect();
            things = in_place(&own.things, things, kind_of);
            songs = in_place(&own.songs, songs, |it| it.track);
            // Another line of cards would move the songs below them, and a sorted
            // list has no place at the end.
            if !own.songs.is_empty() {
                things.truncate(own.things.len());
            }
            if is_in(SongList::is_arranged) {
                songs.truncate(own.songs.len());
            }
            own.is_behind = !things.iter().map(kind_of).eq(kinds)
                || !songs.iter().map(|it| it.track).eq(tracks);
        }
        (own.things, own.songs) = (things.into(), songs);
        *own.places.borrow_mut() = (own.songs.iter())
            .map(|own| (own.track, own.place()))
            .collect();
        if own.songs.is_empty() {
            return found.own_list.clear();
        }
        let tracks = own.songs.iter().map(|it| it.track);
        if list.as_ref().is_some_and(|it| it.read(cx).is_of(tracks)) {
            return;
        }
        let entries = own.songs.iter().map(|own| Entry {
            song: Some(own.song.clone()),
            ..Entry::new(own.track)
        });
        let entries = entries.collect();
        if let Some(list) = list {
            return list.update(cx, |list, cx| list.renew(entries, Moves::Jump, cx));
        }
        let places = own.places.clone();
        let spec = |_: &mut Context<Self>| {
            let mut spec = ListSpec::new(own_source(term));
            spec.columns = Rc::new(|_, _| {
                use TrackColumn::*;
                vec![Index, Cover, Title, Album, Reason, Like, Duration]
            });
            spec.labels = vec![(TrackColumn::Reason, text::search::own_place().into())];
            spec.dress = Some(Rc::new(move |row, track, _| {
                row.reason(places.borrow().get(&track).cloned())
            }));
            spec
        };
        found.own_list.show(entries, spec, cx);
    }

    pub(super) fn own(
        &self,
        found: &Found,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(own) = &found.own else {
            return self.pending(window, cx).into_any_element();
        };
        let things = &own.things;
        let songs = found.own_list.songs().cloned();
        if own.len() == 0 {
            let this = cx.entity();
            let title = text::search::own_nothing(self.shown.words());
            let to_all = Button::new("to-all", text::search::none_of_kind_see_mixed());
            return Message::new(IconName::Search, title)
                .action(to_all.on_click(move |_, _, cx| {
                    this.update(cx, |this, cx| this.turn_to(Tab::All, cx));
                }))
                .below(px(TABS_HEIGHT))
                .into_any_element();
        }
        let grid = (!things.is_empty()).then(|| {
            let (names, things) = (things.clone(), things.clone());
            let shape = CardShape::Row;
            let grid = CardGrid::new(shape, things.len(), move |at, width, window, cx| {
                let (found, details) = &things[at];
                let card = cards::of(best::thing(found), shape, width, window, cx);
                let card = card.details(details.clone());
                let is_artist = matches!(found, BestMatch::Artist(_));
                card.when(is_artist, Card::round).into_any_element()
            })
            .titles(move |at| best::thing(&names[at].0).title.into());
            Section::new("own-things", text::search::own_things()).child(grid)
        });
        let Some(grid) = grid else {
            return div().children(songs).into_any_element();
        };
        let title = text::common::song();
        let songs = songs.map(|songs| Section::new("own-songs", title).child(songs));
        div().child(grid).children(songs).into_any_element()
    }
}
