//! Lists that come in pieces, and what stands at their end meanwhile.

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

/// Where the first piece is kept between runs.
struct Shelf<T> {
    read: Read<T>,
    /// It is written whether or not anybody waits.
    write: Write<T>,
    is_same: fn(&[T], &[T]) -> bool,
}

/// A list as far as it was asked for. It notifies whenever there is more.
pub struct Pieces<T> {
    pub items: Vec<T>,
    /// Of the whole list, where the service tells.
    pub total: Option<u32>,
    ask: Ask<T>,
    /// What sets one apart: the service may give the same one twice.
    key: fn(&T) -> u64,
    shelf: Option<Shelf<T>>,
    /// Counts how often there were other items.
    revision: usize,
    next: Next,
    error: Option<Error>,
    /// Goes on until everything is there.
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

    /// Nothing is known of it yet, and nothing went wrong.
    pub fn is_pending(&self) -> bool {
        matches!(self.next, Next::First) && self.error.is_none() && self.items.is_empty()
    }

    /// What is there is the first piece from last time.
    fn is_old(&self) -> bool {
        matches!(self.next, Next::First) && !self.items.is_empty()
    }

    /// Another one whenever the items are others. An answer can bring as many
    /// as were kept.
    pub fn revision(&self) -> usize {
        self.revision
    }

    pub fn is_asking(&self) -> bool {
        self.asking.is_some()
    }

    pub fn error(&self) -> Option<&Error> {
        self.error.as_ref()
    }

    /// How long it is, once that is known.
    pub fn count(&self) -> Option<usize> {
        if self.is_whole() {
            return Some(self.items.len());
        }
        self.total.map(|total| total as usize)
    }

    /// Asks for the next piece, unless that is on its way or failed.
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
        // Somebody else may be signed in when the answer is there.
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
        // This is the end of that task, which must not be dropped while it runs.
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
                    // What was kept of it is of no use either.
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

    /// Asks again for the piece that could not be had.
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        self.more(cx);
    }

    /// Gets all that is left, for what needs the whole list.
    pub fn all(&mut self, cx: &mut Context<Self>) {
        self.wants_all = true;
        self.more(cx);
    }
}

impl<T: Clone + PartialEq + Serialize + DeserializeOwned + Send + 'static> Pieces<T> {
    /// Shows the first piece from last time until there is an answer. `key` is
    /// what it is kept as.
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

/// A list in pieces, whatever is in it.
pub trait AnyPieces {
    fn is_pending(&self, cx: &App) -> bool;
    /// All of it is there, and that is nothing.
    fn is_none(&self, cx: &App) -> bool;
    /// Why there is nothing of it.
    fn failure<'a>(&self, cx: &'a App) -> Option<&'a Error>;
    fn more(&self, cx: &mut App);
    /// Asks again if that failed.
    fn retry(&self, cx: &mut App);
    /// What goes under the list; the next piece comes this close to it.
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

/// Gets the next piece once the page is scrolled so close to its end. Goes
/// under the list.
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

/// What stands under a list whose next piece could not be had.
pub fn rest_failed(again: impl Fn(&mut Window, &mut App) + 'static) -> Div {
    end_failed(text::pages::rest_not_loaded(), again)
}

/// The same under one that is from last time.
pub fn renewal_failed(again: impl Fn(&mut Window, &mut App) + 'static) -> Div {
    end_failed(text::pages::not_renewed(), again)
}

fn end_failed(text: &'static str, again: impl Fn(&mut Window, &mut App) + 'static) -> Div {
    let again = Button::new("next-piece", text::common::try_again())
        .small()
        .on_click(move |_, window, cx| again(window, cx));
    let failed = Message::new(IconName::CircleAlert, text);
    end().child(failed.line().action(again))
}

fn end() -> Div {
    div().px(px(metrics::GUTTER)).py(px(10.))
}

/// What stands under a list: that more is on its way, or could not be had, or
/// that this is all.
pub fn end_row<T: 'static>(
    pieces: &Entity<Pieces<T>>,
    cx: &App,
) -> Option<impl IntoElement + use<T>> {
    /// Fewer than this one sees to be all.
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

        // As many, but others: they are not added to the old ones.
        *answer.borrow_mut() = Ok(songs(50));
        second.update(cx, Pieces::retry);
        made_up::until(cx, "an answer", |cx| second.read(cx).is_whole());
        second.read_with(cx, |pieces, _| {
            assert_eq!(pieces.items, songs(50));
            assert_ne!(pieces.revision(), before);
        });
    }
}
