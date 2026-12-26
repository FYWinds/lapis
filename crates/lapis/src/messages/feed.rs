//! Lists that the service returns in pages, newest first, and that grow at the
//! top while they are on screen.

use std::collections::HashSet;
use std::hash::Hash;
use std::sync::Arc;

use gpui::{Context, ListAlignment, ListOffset, ListState, Task, px};
use lapis_model::{
    Answer, Backend, Conversation, Cursor, Load, Mention, Notice, Page, PrivateMessage,
};

use crate::services::services;

/// How far beyond the visible area rows are laid out, in pixels.
const OVERDRAW: f32 = 300.;
/// After this many pages in a row without anything new, a list counts as
/// complete.
const BARREN: usize = 3;

/// An item of a list, with its time.
pub trait Item: 'static {
    type Key: Copy + Eq + Hash + 'static;

    fn key(&self) -> Self::Key;
    fn at(&self) -> i64;
}

impl Item for Conversation {
    type Key = u64;

    fn key(&self) -> u64 {
        self.with.id.0
    }

    fn at(&self) -> i64 {
        self.last_at
    }
}

impl Item for PrivateMessage {
    type Key = u64;

    fn key(&self) -> u64 {
        self.id.0
    }

    fn at(&self) -> i64 {
        self.sent_at
    }
}

impl Item for Mention {
    /// The time, the author and the comment, which is not always known.
    type Key = (i64, u64, u64);

    fn key(&self) -> Self::Key {
        let comment = self.comment.as_ref().map_or(0, |(id, _)| id.0);
        (self.written_at, self.author.id.0, comment)
    }

    fn at(&self) -> i64 {
        self.written_at
    }
}

impl Item for Notice {
    type Key = u64;

    fn key(&self) -> u64 {
        self.id
    }

    fn at(&self) -> i64 {
        self.at
    }
}

/// The items loaded so far, and where the next page begins.
struct Loaded<T> {
    items: Vec<T>,
    next: Option<Cursor>,
}

fn without_doubles<T: Item>(items: impl Iterator<Item = T>) -> Vec<T> {
    let mut seen = HashSet::new();
    items.filter(|item| seen.insert(item.key())).collect()
}

/// Puts a new first page in front of the items that were loaded before. They are
/// dropped if the page does not reach them, because there would be a gap, and
/// those that are gone from the part it covers are dropped, too.
fn renewed<T: Item>(old: Loaded<T>, page: Page<T>) -> Loaded<T> {
    // An item whose time has changed may have moved from anywhere.
    let place = |new: &T| {
        let is_same = |it: &T| it.key() == new.key() && it.at() == new.at();
        old.items.iter().position(is_same)
    };
    let covered = page.items.iter().rev().find_map(place);
    match covered.filter(|_| page.next.is_some()) {
        Some(last) => Loaded {
            items: without_doubles(
                page.items
                    .into_iter()
                    .chain(old.items.into_iter().skip(last)),
            ),
            next: old.next,
        },
        None => Loaded {
            items: without_doubles(page.items.into_iter()),
            next: page.next,
        },
    }
}

/// The state of the page after the loaded ones.
#[derive(Default)]
enum Rest {
    #[default]
    Waiting,
    Loading(Task<()>),
    /// Not requested again by itself.
    Failed,
}

type Ask<T> = Box<dyn Fn(&Arc<dyn Backend>, Option<Cursor>) -> Answer<Page<T>>>;

/// Notifies whenever its state changes.
pub struct Feed<T> {
    ask: Ask<T>,
    items: Load<Vec<T>>,
    next: Option<Cursor>,
    rest: Rest,
    /// The number of pages in a row that added nothing.
    barren: usize,
    asking: Task<()>,
    /// Counts the first pages that have arrived.
    renewals: usize,
}

impl<T: Item> Feed<T> {
    pub fn new(
        ask: impl Fn(&Arc<dyn Backend>, Option<Cursor>) -> Answer<Page<T>> + 'static,
    ) -> Self {
        Self {
            ask: Box::new(ask),
            items: Load::default(),
            next: None,
            rest: Rest::default(),
            barren: 0,
            asking: Task::ready(()),
            renewals: 0,
        }
    }

    pub fn load(&self) -> &Load<Vec<T>> {
        &self.items
    }

    pub fn items(&self) -> &[T] {
        self.items.value().map_or(&[], Vec::as_slice)
    }

    /// For changes that the service was told about.
    pub fn change(&mut self, change: impl FnOnce(&mut Vec<T>), cx: &mut Context<Self>) {
        if let Some(items) = self.items.value_mut() {
            change(items);
            cx.notify();
        }
    }

    pub fn has_more(&self) -> bool {
        self.next.is_some()
    }

    pub fn is_loading_more(&self) -> bool {
        matches!(self.rest, Rest::Loading(_))
    }

    pub fn has_more_failed(&self) -> bool {
        matches!(self.rest, Rest::Failed)
    }

    pub fn renewals(&self) -> usize {
        self.renewals
    }

    /// Forgets everything, and stops all requests.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.items.clear();
        (self.next, self.rest, self.barren) = (None, Rest::Waiting, 0);
        self.asking = Task::ready(());
        cx.notify();
    }

    /// Requests the first page. The loaded items stay in the meantime, and if
    /// the request fails.
    pub fn renew(&mut self, cx: &mut Context<Self>) {
        self.items.begin();
        let answer = services(cx).ask(|it| (self.ask)(it, None));
        self.asking = cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                let answer = answer.map(|page| this.take(page));
                this.items.finish(answer);
                cx.notify();
            });
        });
        cx.notify();
    }

    /// Drops the request for the first page. Returns whether there was one.
    pub fn stop_renewing(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.items.is_loading() {
            return false;
        }
        self.asking = Task::ready(());
        match self.items.value_mut().map(std::mem::take) {
            Some(items) => self.items.finish(Ok(items)),
            None => self.items.clear(),
        }
        cx.notify();
        true
    }

    /// Returns all items, now that a new first page has arrived.
    fn take(&mut self, page: Page<T>) -> Vec<T> {
        self.renewals += 1;
        let before = self.next.clone();
        let old = Loaded {
            items: (self.items.value_mut())
                .map(std::mem::take)
                .unwrap_or_default(),
            next: before.clone(),
        };
        let Loaded { items, next } = renewed(old, page);
        if next != before {
            // The page that is being loaded no longer continues the list.
            self.rest = Rest::Waiting;
            self.barren = 0;
        }
        self.next = next;
        items
    }

    /// Requests the next page, unless that has failed before.
    pub fn more(&mut self, cx: &mut Context<Self>) {
        if matches!(self.rest, Rest::Waiting) {
            self.retry_more(cx);
        }
    }

    pub fn retry_more(&mut self, cx: &mut Context<Self>) {
        let Some(from) = self.next.clone().filter(|_| !self.is_loading_more()) else {
            return;
        };
        let answer = services(cx).ask(|it| (self.ask)(it, Some(from)));
        self.rest = Rest::Loading(cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                let done = std::mem::replace(&mut this.rest, Rest::Failed);
                if let Rest::Loading(task) = done {
                    // This is the running task. Dropping it would cancel it.
                    task.detach();
                }
                if let (Ok(page), Some(items)) = (answer, this.items.value_mut()) {
                    let before = items.len();
                    let all = std::mem::take(items).into_iter().chain(page.items);
                    *items = without_doubles(all);
                    let is_barren = items.len() == before;
                    this.barren = if is_barren { this.barren + 1 } else { 0 };
                    // Otherwise the same request would be repeated forever.
                    let goes_on = page.next != this.next && this.barren < BARREN;
                    this.next = page.next.filter(|_| goes_on);
                    this.rest = Rest::Waiting;
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

/// The scroll state of a list whose rows have different heights, and what its
/// rows were when they were last measured.
pub struct Rows<K> {
    list: ListState,
    keys: Vec<K>,
}

impl<K: PartialEq> Rows<K> {
    /// `others` is the number of rows after those with a key.
    pub fn new(alignment: ListAlignment, others: usize) -> Self {
        Self {
            list: ListState::new(others, alignment, px(OVERDRAW)),
            keys: Vec::new(),
        }
    }

    pub fn list(&self) -> &ListState {
        &self.list
    }

    /// Keeps what is on screen in place, unless the list is at its start (or, if
    /// it is aligned to the bottom, at its end).
    pub fn set(&mut self, keys: Vec<K>) {
        let same = |pairs: &mut dyn Iterator<Item = (&K, &K)>| {
            pairs.take_while(|(old, new)| old == new).count()
        };
        let before = same(&mut self.keys.iter().zip(&keys));
        let after = {
            let (old, new) = (&self.keys[before..], &keys[before..]);
            same(&mut old.iter().rev().zip(new.iter().rev()))
        };
        let changed = before..self.keys.len() - after;
        let count = keys.len() - after - before;
        let top = self.list.logical_scroll_top();
        // The list loses its place if the row there is among the replaced ones.
        let stays = (self.keys.get(top.item_ix))
            .filter(|_| changed.contains(&top.item_ix))
            .and_then(|key| keys.iter().position(|it| it == key));
        if !changed.is_empty() || count > 0 {
            self.list.splice(changed, count);
        }
        if let Some(item_ix) = stays {
            self.list.scroll_to(ListOffset { item_ix, ..top });
        }
        self.keys = keys;
    }

    /// Like [`Self::set`], and stays at the top if the list was there.
    pub fn set_from_top(&mut self, keys: Vec<K>) {
        let top = self.list.logical_scroll_top();
        self.set(keys);
        if top.item_ix == 0 && top.offset_in_item <= px(0.) {
            self.list.scroll_to(ListOffset::default());
        }
    }
}

#[cfg(test)]
mod tests {
    use lapis_model::NoticeAct;

    use super::*;

    /// The ID and the time of each item.
    fn loaded(items: &[(u64, i64)], next: Option<&str>) -> Loaded<Notice> {
        let items = items.iter().map(|&(id, at)| Notice {
            id,
            at,
            by: None,
            act: NoticeAct::Unknown,
        });
        Loaded {
            items: items.collect(),
            next: next.map(Cursor::new),
        }
    }

    fn put_before(
        old: (&[(u64, i64)], Option<&str>),
        new: (&[(u64, i64)], Option<&str>),
    ) -> (Vec<u64>, Option<Cursor>) {
        let Loaded { items, next } = loaded(new.0, new.1);
        let page = Page {
            items,
            total: None,
            next,
        };
        let all = renewed(loaded(old.0, old.1), page);
        (all.items.iter().map(|it| it.id).collect(), all.next)
    }

    #[test]
    fn a_new_first_page_joins_the_older_ones() {
        let old = &[(5, 50), (4, 40), (3, 30), (2, 20)];
        let (end, first) = (Some(Cursor::new("end")), Some(Cursor::new("first")));
        let renew = |new: &[(u64, i64)], next| put_before((old, Some("end")), (new, next));

        let new = &[(6, 60), (5, 50), (4, 40)];
        assert_eq!(
            renew(new, Some("first")),
            (vec![6, 5, 4, 3, 2], end.clone())
        );
        // 4 is gone, and 2 has moved to the top.
        let new = &[(2, 70), (5, 50), (3, 30)];
        assert_eq!(renew(new, Some("first")), (vec![2, 5, 3], end.clone()));
        // The last item of the page has moved, which says nothing about 4 and 3.
        let new = &[(5, 80), (2, 70)];
        assert_eq!(renew(new, Some("first")), (vec![5, 2], first.clone()));
        // Too much is new: there may be more between the page and the old items.
        let new = &[(9, 90), (8, 80)];
        assert_eq!(renew(new, Some("first")), (vec![9, 8], first));
        // The page is the whole list.
        assert_eq!(renew(&[(5, 50)], None), (vec![5], None));
    }

    #[test]
    fn rows_that_stay_keep_their_place() {
        let mut rows = Rows::new(ListAlignment::Top, 1);
        rows.set(vec![3, 2, 1]);
        assert_eq!(rows.list.item_count(), 4);
        let at = |item_ix| ListOffset {
            item_ix,
            offset_in_item: px(7.),
        };
        rows.list.scroll_to(at(1));
        rows.set_from_top(vec![5, 4, 3, 2, 1, 0]);
        assert_eq!(rows.list.item_count(), 7);
        let top = rows.list.logical_scroll_top();
        assert_eq!((top.item_ix, top.offset_in_item), (3, px(7.)));

        rows.list.scroll_to(ListOffset::default());
        rows.set_from_top(vec![6, 5, 4]);
        assert_eq!(rows.list.item_count(), 4);
        assert_eq!(rows.list.logical_scroll_top().item_ix, 0);
    }
}

#[cfg(all(test, feature = "devtools"))]
mod endless {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui::{AppContext as _, TestAppContext};
    use lapis_model::NoticeAct;

    use super::*;
    use crate::made_up::{self, until};

    /// Loads everything, and returns the number of requests and of items.
    fn load(page: fn(u64) -> (u64, &'static str), cx: &mut TestAppContext) -> (u64, usize) {
        let asked = Rc::new(Cell::new(0));
        let asks = asked.clone();
        let feed = cx.new(|_| {
            Feed::new(move |_, _| {
                asks.set(asks.get() + 1);
                let (id, next) = page(asks.get());
                let item = Notice {
                    id,
                    at: 0,
                    by: None,
                    act: NoticeAct::Unknown,
                };
                let page = Page {
                    items: vec![item],
                    total: None,
                    next: Some(Cursor::new(next)),
                };
                Box::pin(async move { Ok(page) })
            })
        });
        feed.update(cx, |feed, cx| feed.renew(cx));
        until(cx, "the first page", |cx| feed.read(cx).renewals() == 1);
        while feed.read_with(cx, |feed, _| feed.has_more()) && asked.get() < 20 {
            feed.update(cx, |feed, cx| feed.more(cx));
            until(cx, "a page", |cx| !feed.read(cx).is_loading_more());
        }
        (
            asked.get(),
            feed.read_with(cx, |feed, _| feed.items().len()),
        )
    }

    #[gpui::test]
    fn a_list_ends_when_the_service_repeats_itself(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let same_cursor = |count| (count, "1");
        assert_eq!(load(same_cursor, cx), (2, 2));
        let nothing_new = |count: u64| (1, ["1", "2"][count as usize % 2]);
        assert_eq!(load(nothing_new, cx), (1 + BARREN as u64, 1));
        // Two pages without anything new, and then the list goes on.
        let pause = |count: u64| match count {
            1..=3 => (1, ["1", "2", "3"][count as usize - 1]),
            _ => (count, "4"),
        };
        assert_eq!(load(pause, cx), (5, 3));
    }
}
