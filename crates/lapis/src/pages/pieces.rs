//! Lists that come in pieces, and what stands at their end meanwhile.

use std::rc::Rc;

use gpui::{
    App, Context, Div, Entity, IntoElement, Pixels, Task, Window, canvas, div, prelude::*, px,
};
use lapis_model::{Answer, Cursor, Error, Page};
use lapis_ui::{ActiveTheme, Button, IconName, Message, Spinner, metrics};

type Ask<T> = Rc<dyn Fn(Option<Cursor>, &App) -> Answer<Page<T>>>;

enum Next {
    First,
    After(Cursor),
    End,
}

/// A list as far as it was asked for. It notifies whenever there is more.
pub struct Pieces<T> {
    pub items: Vec<T>,
    /// Of the whole list, where the service tells.
    pub total: Option<u32>,
    ask: Ask<T>,
    /// What sets one apart: the service may give the same one twice.
    key: fn(&T) -> u64,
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
        matches!(self.next, Next::First) && self.error.is_none()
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
        let answer = (self.ask)(from, cx);
        self.asking = Some(cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| this.came(answer, cx));
        }));
        cx.notify();
    }

    fn came(&mut self, answer: lapis_model::Result<Page<T>>, cx: &mut Context<Self>) {
        // This is the end of that task, which must not be dropped while it runs.
        self.asking.take().into_iter().for_each(Task::detach);
        match answer {
            Ok(page) => {
                let known: std::collections::HashSet<u64> =
                    self.items.iter().map(self.key).collect();
                let is_new = |item: &T| !known.contains(&(self.key)(item));
                self.items.extend(page.items.into_iter().filter(is_new));
                self.total = page.total.or(self.total);
                self.next = page.next.map_or(Next::End, Next::After);
                if self.wants_all {
                    self.more(cx);
                }
            }
            Err(error) => self.error = Some(error),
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
    let again = Button::new("next-piece", "再试一次")
        .small()
        .on_click(move |_, window, cx| again(window, cx));
    let failed = Message::new(IconName::CircleAlert, "后面的没能加载出来");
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
        return Some(rest_failed(retry));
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
            .child("正在加载");
        return Some(end().child(loading));
    }
    let all = line.text_color(theme.text_tertiary).child("没有更多了");
    (state.items.len() > FEW).then(|| end().child(all))
}
