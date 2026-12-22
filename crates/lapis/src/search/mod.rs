//! Looking for words from anywhere in the app.

mod panel;

use std::ops::Range;
use std::sync::{Arc, Mutex, PoisonError};

use gpui::{App, Entity, Global, Window};
use lapis_model::SearchQuery;

pub use self::panel::SearchPanel;
use crate::navigator;
use crate::route::Route;
use crate::services::services;

/// What was searched for since the start. The name of a page has to be small,
/// so it holds a place in here.
static ASKED: Mutex<Vec<SearchQuery>> = Mutex::new(Vec::new());

/// Something that was searched for.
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

    /// Where these words were looked for last, corrected or not.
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

/// What was asked for last and not looked at yet: that is not a way back.
static ASKED_ANEW: Mutex<Option<Term>> = Mutex::new(None);

struct Panel(Entity<SearchPanel>);

impl Global for Panel {}

/// Names what belongs to the field words are typed into.
pub fn install(panel: &Entity<SearchPanel>, cx: &mut App) {
    cx.set_global(Panel(panel.clone()));
}

/// Searches for this as if it had been typed.
pub fn go(words: &str, cx: &mut App) {
    let words = words.trim();
    if !words.is_empty() {
        open(SearchQuery::new(words), cx);
    }
}

/// Opens what is found, and remembers the words.
pub fn open(query: SearchQuery, cx: &mut App) {
    let added = services(cx).engine.profile().add_search(&query.words);
    cx.background_executor()
        .spawn(async move {
            if let Err(error) = added.await {
                log::warn!("a search was not remembered: {error}");
            }
        })
        .detach();
    let term = Term::of(query);
    *ASKED_ANEW.lock().unwrap_or_else(PoisonError::into_inner) = Some(term);
    navigator::go(Route::Search(term), cx);
    let Some(Panel(panel)) = cx.try_global() else {
        return;
    };
    let panel = panel.clone();
    navigator::in_window(cx, move |window: &mut Window, cx| {
        panel.update(cx, |panel, cx| panel.leave(window, cx));
    });
}

/// Whether the user searched for this just now, rather than came back to it.
pub fn take_asked(term: Term) -> bool {
    let mut asked = ASKED_ANEW.lock().unwrap_or_else(PoisonError::into_inner);
    asked.take() == Some(term)
}

/// Where these words are in a text, whichever case and width their letters
/// have. Several words are found one by one.
pub fn hits(text: &str, words: &str) -> Vec<Range<usize>> {
    let words: Vec<Vec<char>> = words
        .split_whitespace()
        .map(|word| word.chars().map(plain).collect())
        .collect();
    let letters: Vec<(usize, char)> = text
        .char_indices()
        .map(|(at, letter)| (at, plain(letter)))
        .collect();
    let mut hits: Vec<Range<usize>> = Vec::new();
    let mut place = 0;
    while place < letters.len() {
        let rest = &letters[place..];
        let begins = |word: &&Vec<char>| {
            word.len() <= rest.len() && word.iter().zip(rest).all(|(one, (_, other))| one == other)
        };
        let longest = words.iter().filter(begins).map(Vec::len).max();
        match longest {
            Some(length) if length > 0 => {
                let end = rest.get(length).map_or(text.len(), |(at, _)| *at);
                hits.push(rest[0].0..end);
                place += length;
            }
            _ => place += 1,
        }
    }
    hits
}

/// A letter without its case and width.
fn plain(letter: char) -> char {
    let letter = match letter {
        '\u{ff01}'..='\u{ff5e}' => char::from_u32(u32::from(letter) - 0xfee0).unwrap_or(letter),
        '\u{3000}' => ' ',
        _ => letter,
    };
    letter.to_lowercase().next().unwrap_or(letter)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_found_in_any_case_and_width() {
        let found = |text: &str, words: &str| -> Vec<String> {
            let hits = hits(text, words);
            hits.into_iter().map(|hit| text[hit].to_owned()).collect()
        };
        assert_eq!(found("去 ＭＯＮＯ 的 mono", "Mono"), ["ＭＯＮＯ", "mono"]);
        assert_eq!(found("北岛电台，在北岛", "北岛"), ["北岛", "北岛"]);
        assert_eq!(found("Big Yellow Taxi", "taxi big"), ["Big", "Taxi"]);
        assert_eq!(found("aaa", "aa"), ["aa"]);
        assert!(found("别的", "北岛").is_empty());
        assert!(found("别的", "  ").is_empty());
    }
}
