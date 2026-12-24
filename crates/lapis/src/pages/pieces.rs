//! Paginated lists, and the status row below them.

use std::rc::Rc;

use gpui::{
    App, Context, Div, Entity, IntoElement, Pixels, Task, Window, canvas, div, prelude::*, px,
};
use lapis_model::{Answer, Cursor, Error, ErrorKind, Page};
use lapis_store::{CacheKey, Cached, Profile, Reply};
use lapis_ui::{ActiveTheme, Button, IconName, Message, Spinner, metrics};
use serde::{Serialize, de::DeserializeOwned};

use crate::app::network::Back;
use crate::data::asked::or_kept;
use crate::services::services;
use crate::text;

type Ask<T> = Rc<dyn Fn(Option<Cursor>, &App) -> Answer<Page<T>>>;

enum Next {
    First,
    After(Cursor),
    End,
}

type Read<T> = Box<dyn Fn(&Profile) -> Reply<Option<Cached<Page<T>>>>>;
type Write<T> = Box<dyn Fn(&Profile, &Page<T>)>;

/// Persistent cache for the first page of results.
struct Shelf<T> {
    read: Read<T>,
    /// Starts writing without waiting for the result.
    write: Write<T>,
    is_same: fn(&[T], &[T]) -> bool,
}

/// The part of a list that has been loaded so far. Notifies when it changes.
pub struct Pieces<T> {
    pub items: Vec<T>,
    /// The size of the whole list, if the service returns it.
    pub total: Option<u32>,
    ask: Ask<T>,
    /// Identifies an item, because the service may return it more than once.
    key: fn(&T) -> u64,
    shelf: Option<Shelf<T>>,
    /// Incremented whenever `items` changes.
    revision: usize,
    next: Next,
    error: Option<Error>,
    /// Keep requesting pages until the list is complete.
    wants_all: bool,
    asking: Option<Task<()>>,
}

impl<T: 'static> Pieces<T> {
    pub fn new(
        key: fn(&T) -> u64,
        ask: impl Fn(Option<Cursor>, &App) -> Answer<Page<T>> + 'static,
    ) -> Self {
        Self {
            items: Vec::new(),
            total: None,
            ask: Rc::new(ask),
            key,
            shelf: None,
            revision: 0,
            next: Next::First,
            error: None,
            wants_all: false,
            asking: None,
        }
    }

    pub fn is_whole(&self) -> bool {
        matches!(self.next, Next::End)
    }

    /// Whether there are no items yet and no error.
    pub fn is_pending(&self) -> bool {
        matches!(self.next, Next::First) && self.error.is_none() && self.items.is_empty()
    }

    /// Whether the items are the cached first page.
    fn is_old(&self) -> bool {
        matches!(self.next, Next::First) && !self.items.is_empty()
    }

    /// Changes whenever the items change. The number of items is not enough to
    /// detect that, because a response can have as many as the cache.
    pub fn revision(&self) -> usize {
        self.revision
    }

    pub fn is_asking(&self) -> bool {
        self.asking.is_some()
    }

    pub fn error(&self) -> Option<&Error> {
        self.error.as_ref()
    }

    /// The size of the whole list, if known.
    pub fn count(&self) -> Option<usize> {
        if self.is_whole() {
            return Some(self.items.len());
        }
        self.total.map(|total| total as usize)
    }

    /// Requests the next page, unless a request is running or has failed.
    pub fn more(&mut self, cx: &mut Context<Self>) {
        if self.asking.is_some() || self.error.is_some() {
            return;
        }
        let from = match &self.next {
            Next::First => None,
            Next::After(cursor) => Some(cursor.clone()),
            Next::End => return,
        };
        let is_first = from.is_none();
        let answer = (self.ask)(from, cx);
        // Another user may be signed in when the response arrives.
        let profile = services(cx).engine.profile();
        let shelf = (self.shelf.as_ref()).filter(|_| is_first && self.items.is_empty());
        let kept = shelf.map(|shelf| (shelf.read)(&profile));
        self.asking = Some(cx.spawn(async move |this, cx| {
            let answer = or_kept(kept, answer, |kept| {
                let _ = this.update(cx, |this, cx| {
                    this.total = kept.value.total;
                    this.replace(kept.value.items);
                    cx.notify();
                });
            });
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| this.came(answer, is_first, &profile, cx));
        }));
        cx.notify();
    }

    fn replace(&mut self, items: Vec<T>) {
        self.items = items;
        self.revision += 1;
    }

    fn came(
        &mut self,
        answer: lapis_model::Result<Page<T>>,
        is_first: bool,
        profile: &Profile,
        cx: &mut Context<Self>,
    ) {
        // This is the running task. Dropping it would cancel it.
        self.asking.take().into_iter().for_each(Task::detach);
        match answer {
            Ok(page) if is_first => {
                let shelf = self.shelf.as_ref();
                let is_same = shelf.is_some_and(|it| (it.is_same)(&self.items, &page.items));
                if let Some(shelf) = shelf {
                    (shelf.write)(profile, &page);
                }
                self.total = page.total;
                self.next = page.next.map_or(Next::End, Next::After);
                if !is_same {
                    self.replace(page.items);
                }
            }
            Ok(page) => {
                let known: std::collections::HashSet<u64> =
                    self.items.iter().map(self.key).collect();
                let is_new = |item: &T| !known.contains(&(self.key)(item));
                self.items.extend(page.items.into_iter().filter(is_new));
                self.revision += 1;
                self.total = page.total.or(self.total);
                self.next = page.next.map_or(Next::End, Next::After);
            }
            Err(error) => {
                if is_first && error.is_gone() {
                    // The cached items are no longer valid either.
                    self.total = None;
                    self.replace(Vec::new());
                }
                self.error = Some(error);
            }
        }
        if self.wants_all {
            self.more(cx);
        }
        cx.notify();
    }

    /// Repeats the request that failed.
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        self.more(cx);
    }

    /// Loads the rest of the list, for features that need all of it.
    pub fn all(&mut self, cx: &mut Context<Self>) {
        self.wants_all = true;
        self.more(cx);
    }
}

impl<T: Clone + PartialEq + Serialize + DeserializeOwned + Send + 'static> Pieces<T> {
    /// Shows the cached first page until there is a response. `key` is its
    /// cache key.
    pub fn kept(
        mut self,
        key: impl Fn() -> CacheKey<Page<T>> + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let key = Rc::new(key);
        let read = key.clone();
        self.shelf = Some(Shelf {
            read: Box::new(move |profile| profile.cached(read())),
            write: Box::new(move |profile, page| drop(profile.cache(key(), page.clone()))),
            is_same: |there, new| there == new,
        });
        let network = services(cx).network.clone();
        cx.subscribe(&network, |this, _, _: &Back, cx| {
            let error = this.error.as_ref();
            if error.is_some_and(|error| error.kind == ErrorKind::Offline) {
                this.retry(cx);
            }
        })
        .detach();
        self
    }
}

/// [`Pieces`] with any type of item.
pub trait AnyPieces {
    fn is_pending(&self, cx: &App) -> bool;
    /// Whether the list is completely loaded and empty.
    fn is_none(&self, cx: &App) -> bool;
    /// The error, if there are no items to show.
    fn failure<'a>(&self, cx: &'a App) -> Option<&'a Error>;
    fn more(&self, cx: &mut App);
    /// Repeats the last request if it failed.
    fn retry(&self, cx: &mut App);
    /// The element below the list. It requests the next page when it is within
    /// `distance` of the visible area.
    fn end(&self, distance: Pixels, cx: &App) -> Div;
}

impl<T: 'static> AnyPieces for Entity<Pieces<T>> {
    fn is_pending(&self, cx: &App) -> bool {
        self.read(cx).is_pending()
    }

    fn is_none(&self, cx: &App) -> bool {
        let pieces = self.read(cx);
        pieces.is_whole() && pieces.items.is_empty()
    }

    fn failure<'a>(&self, cx: &'a App) -> Option<&'a Error> {
        let pieces = self.read(cx);
        pieces.error().filter(|_| pieces.items.is_empty())
    }

    fn more(&self, cx: &mut App) {
        self.update(cx, |pieces, cx| pieces.more(cx));
    }

    fn retry(&self, cx: &mut App) {
        if self.read(cx).error().is_some() {
            self.update(cx, |pieces, cx| pieces.retry(cx));
        }
    }

    fn end(&self, distance: Pixels, cx: &App) -> Div {
        div()
            .children(at_end(self, distance, cx))
            .children(end_row(self, cx))
    }
}

/// An element for the end of the list that requests the next page when it is
/// within `distance` of the visible area.
pub fn at_end<T: 'static>(
    pieces: &Entity<Pieces<T>>,
    distance: Pixels,
    cx: &App,
) -> Option<impl IntoElement + use<T>> {
    let state = pieces.read(cx);
    if state.is_whole() || state.asking.is_some() || state.error.is_some() {
        return None;
    }
    let pieces = pieces.clone();
    Some(
        canvas(
            move |bounds, window: &mut Window, cx| {
                if bounds.top() < window.viewport_size().height + distance {
                    cx.defer(move |cx| pieces.update(cx, |it, cx| it.more(cx)));
                }
            },
            |_, _, _, _| {},
        )
        .w_full()
        .h(px(1.)),
    )
}

/// The row below a list whose next page failed to load.
pub fn rest_failed(again: impl Fn(&mut Window, &mut App) + 'static) -> Div {
    end_failed(text::pages::rest_not_loaded(), again)
}

/// The row below a cached list that could not be refreshed.
pub fn renewal_failed(again: impl Fn(&mut Window, &mut App) + 'static) -> Div {
    end_failed(text::pages::not_renewed(), again)
}

fn end_failed(text: &'static str, again: impl Fn(&mut Window, &mut App) + 'static) -> Div {
    let again = Button::new("next-piece", text::common::retry())
        .small()
        .on_click(move |_, window, cx| again(window, cx));
    let failed = Message::new(IconName::CircleAlert, text);
    end().child(failed.line().action(again))
}

fn end() -> Div {
    div().px(px(metrics::GUTTER)).py(px(10.))
}

/// The row below a list: loading, failed, or the end of the list.
pub fn end_row<T: 'static>(
    pieces: &Entity<Pieces<T>>,
    cx: &App,
) -> Option<impl IntoElement + use<T>> {
    /// Lists up to this length do not need a row that marks the end.
    const FEW: usize = 12;
    let state = pieces.read(cx);
    let theme = cx.theme();
    if state.error.is_some() {
        let pieces = pieces.clone();
        let retry = move |_: &mut Window, cx: &mut App| pieces.update(cx, |it, cx| it.retry(cx));
        return Some(if state.is_old() {
            renewal_failed(retry)
        } else {
            rest_failed(retry)
        });
    }
    let line = div()
        .h(px(36.))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .text_size(theme.text_small);
    if !state.is_whole() {
        let loading = line
            .text_color(theme.text_secondary)
            .child(Spinner::new(px(14.), theme.text_secondary))
            .child(text::common::loading());
        return Some(end().child(loading));
    }
    let all = line
        .text_color(theme.text_tertiary)
        .child(text::common::no_more());
    (state.items.len() > FEW).then(|| end().child(all))
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use std::cell::RefCell;
    use std::future::ready;

    use gpui::TestAppContext;
    use lapis_model::{ArtistId, Song, SongId};

    use super::*;
    use crate::made_up;

    fn songs(from: u64) -> Vec<Song> {
        lapis_fixtures::picks(SongId(from), 3).songs
    }

    #[gpui::test]
    fn the_first_piece_from_last_time_gives_way_to_the_answer(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let failed = || Err(Error::new(ErrorKind::Server, ""));
        let answer = Rc::new(RefCell::new(Ok(songs(1))));
        let open = |cx: &mut TestAppContext| {
            let answer = answer.clone();
            cx.new(|cx| {
                let ask = move |_: Option<Cursor>, _: &App| -> Answer<Page<Song>> {
                    let page = answer.borrow().clone().map(|items| Page {
                        items,
                        total: None,
                        next: None,
                    });
                    Box::pin(ready(page))
                };
                let key = || CacheKey::artist_songs(ArtistId(1));
                let mut pieces = Pieces::new(|song: &Song| song.id.0, ask).kept(key, cx);
                pieces.more(cx);
                pieces
            })
        };
        let first = open(cx);
        made_up::until(cx, "an answer", |cx| first.read(cx).is_whole());

        *answer.borrow_mut() = failed();
        let second = open(cx);
        made_up::until(cx, "a failure", |cx| second.read(cx).error().is_some());
        let before = second.read_with(cx, |pieces, _| {
            assert_eq!(pieces.items, songs(1));
            assert!(pieces.is_old() && !pieces.is_whole() && !pieces.is_pending());
            pieces.revision()
        });

        // The same number of different songs has to replace the old ones.
        *answer.borrow_mut() = Ok(songs(50));
        second.update(cx, Pieces::retry);
        made_up::until(cx, "an answer", |cx| second.read(cx).is_whole());
        second.read_with(cx, |pieces, _| {
            assert_eq!(pieces.items, songs(50));
            assert_ne!(pieces.revision(), before);
        });
    }
}
