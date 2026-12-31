//! The results in the user's own music.

use std::collections::HashMap;
use std::rc::Rc;

use gpui::{AnyElement, Context, SharedString, Window, div, prelude::*, px};
use lapis_find::Query;
use lapis_model::{BestMatch, Track};
use lapis_ui::{Button, Card, CardGrid, CardShape, IconName, Message, Section, TrackColumn};

use super::body::TABS_HEIGHT;
use super::found::Found;
use super::{SearchPage, Tab, best, source};
use crate::search::{self, Term};
use crate::song_list::{Entry, ListSpec};
use crate::text;
use crate::things::cards;

/// The matches that are not songs, with the text below their names.
pub(super) type Things = Rc<[(BestMatch, SharedString)]>;

impl SearchPage {
    /// Searches the user's own music. Nothing is requested for this.
    pub(super) fn find_own(&mut self, term: Term, cx: &mut Context<Self>) {
        let Some(reading) = search::read_own(cx) else {
            return;
        };
        let own = reading.all(Query::new(&term.words()), cx);
        let finding = cx.spawn(async move |this, cx| {
            let (query, own) = own.await;
            let _ = this.update(cx, |this, cx| {
                this.list_own(term, &query, own, cx);
                this.settle(cx);
            });
        });
        if let Some(found) = self.found.get_mut(&term) {
            found.finding_own = finding;
        }
    }

    fn list_own(&mut self, term: Term, query: &Query, own: search::AllOwn, cx: &mut Context<Self>) {
        let Some(found) = self.found.get_mut(&term) else {
            return;
        };
        let things = own.things.into_iter().map(|it| {
            let details = search::describe(&it, query, cx).1.text().clone();
            (it, details)
        });
        found.own = Some(things.collect());
        if own.songs.is_empty() {
            return;
        }
        let places: HashMap<Track, SharedString> = (own.songs.iter())
            .map(|own| (own.track, own.place()))
            .collect();
        let entries = own.songs.into_iter().map(|own| Entry {
            song: Some(own.song),
            ..Entry::new(own.track)
        });
        let spec = |_: &mut Context<Self>| {
            let mut spec = ListSpec::new(source(term));
            spec.columns = Rc::new(|_, _| {
                use TrackColumn::*;
                vec![Index, Cover, Title, Album, Reason, Like, Duration]
            });
            spec.labels = vec![(TrackColumn::Reason, text::search::own_place().into())];
            spec.dress = Some(Rc::new(move |row, track, _| {
                row.reason(places.get(&track).cloned())
            }));
            spec
        };
        found.own_list.show(entries.collect(), spec, cx);
    }

    pub(super) fn own(
        &self,
        found: &Found,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(things) = &found.own else {
            return self.pending(window, cx).into_any_element();
        };
        let songs = found.own_list.songs().cloned();
        if songs.is_none() && things.is_empty() {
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
