//! Search from anywhere in the app.

mod history;
mod own;
mod panel;

use std::sync::{Arc, Mutex, PoisonError};

use gpui::{App, Entity, Global, SharedString, Window};
use lapis_model::SearchQuery;
use lapis_ui::InputState;

pub use self::history::History;
pub use self::own::{All as AllOwn, OwnSong, read as read_own, watch as watch_own};
pub use self::panel::{SearchPanel, describe};
use crate::pages;
use crate::services::services;
use crate::shell::navigator;
use crate::shell::route::Route;

/// Every search since the app started. A route has to be small, so it only
/// holds an index into this list.
static ASKED: Mutex<Vec<SearchQuery>> = Mutex::new(Vec::new());

/// A search, as an index into `ASKED`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Term(u32);

impl Term {
    pub fn of(query: SearchQuery) -> Self {
        let mut asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
        let place = asked.iter().position(|it| *it == query);
        let place = place.unwrap_or_else(|| {
            asked.push(query);
            asked.len() - 1
        });
        Self(place as u32)
    }

    /// The latest search for these words, with or without correction.
    pub fn named(words: &str) -> Self {
        let asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
        match asked.iter().rposition(|it| &*it.words == words) {
            Some(place) => Self(place as u32),
            None => {
                drop(asked);
                Self::of(SearchQuery::new(words))
            }
        }
    }

    pub fn query(self) -> SearchQuery {
        let asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
        asked[self.0 as usize].clone()
    }

    pub fn words(self) -> Arc<str> {
        self.query().words
    }
}

/// The latest new search, until its page opens. Going back to an earlier search
/// doesn't set this.
static ASKED_ANEW: Mutex<Option<Term>> = Mutex::new(None);

struct Panel(Entity<SearchPanel>);

impl Global for Panel {}

/// Registers the panel that belongs to the search field.
pub fn install(panel: &Entity<SearchPanel>, cx: &mut App) {
    cx.set_global(Panel(panel.clone()));
}

/// Searches for the words as if they had been typed.
pub fn go(words: &str, cx: &mut App) {
    let words = words.trim();
    if !words.is_empty() {
        open(SearchQuery::new(words), cx);
    }
}

/// Opens the results and adds the words to the history.
pub fn open(query: SearchQuery, cx: &mut App) {
    let history = services(cx).searches.clone();
    history.update(cx, |history, cx| history.add(&query.words, cx));
    let term = Term::of(query);
    let route = Route::Search(term);
    if navigator::is_at(route, cx) {
        navigator::in_window(cx, |_, cx| pages::search_own_again(cx));
    } else {
        *ASKED_ANEW.lock().unwrap_or_else(PoisonError::into_inner) = Some(term);
    }
    navigator::go(route, cx);
    let Some(Panel(panel)) = cx.try_global() else {
        return;
    };
    let panel = panel.clone();
    navigator::in_window(cx, move |window: &mut Window, cx| {
        panel.update(cx, |panel, cx| panel.leave(window, cx));
    });
}

/// Opens the results in the user's own music.
fn open_own(query: SearchQuery, cx: &mut App) {
    open(query, cx);
    navigator::in_window(cx, |_, cx| pages::show_own_results(cx));
}

/// Whether the user just started this search, rather than going back to it.
pub fn take_asked(term: Term) -> bool {
    let mut asked = ASKED_ANEW.lock().unwrap_or_else(PoisonError::into_inner);
    asked.take() == Some(term)
}

/// The text to search for in a list. `None` while an input method composes the
/// first letters: they match little by themselves, and the list would be empty
/// until the next one is typed.
pub fn typed(find: &InputState) -> Option<SharedString> {
    const FIRST: usize = 3;
    let words = find.value();
    let letters = words.chars().filter(|it| it.is_alphanumeric());
    (!find.is_composing() || letters.take(FIRST).count() == FIRST).then_some(words)
}
