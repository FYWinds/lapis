//! Searches the settings by name.

use std::ops::Range;

use gpui::{AnyElement, App, ClickEvent, Context, SharedString, Window, div, prelude::*, px};
use lapis_find::{Found, Query};
use lapis_ui::{ActiveTheme, Ground, Grounded};

use super::item::Item;
use super::{Section, SettingsLayer};
use crate::search;
use crate::things::song_marks::marked;

/// A search result.
#[derive(Clone)]
pub struct Hit {
    section: Section,
    item: SharedString,
    label: SharedString,
    /// The parts of the label that match the search.
    matches: Vec<Range<usize>>,
}

impl SettingsLayer {
    /// The text that is searched for.
    pub(super) fn typed(&self, cx: &App) -> SharedString {
        search::typed(self.find.read(cx)).unwrap_or_else(|| self.query.clone())
    }

    pub(super) fn search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.typed(cx);
        // The field also notifies when only its cursor has moved.
        if query == self.query {
            return;
        }
        self.hits = self.found(&query, window, cx);
        self.query = query;
        self.active = 0;
        self.hits_scroll.set_offset(gpui::point(px(0.), px(0.)));
        cx.notify();
    }

    pub(super) fn found(&self, query: &str, window: &mut Window, cx: &mut App) -> Vec<Hit> {
        let first = Query::new(query.split_whitespace().next().unwrap_or_default());
        let query = Query::new(query);
        if query.is_empty() {
            return Vec::new();
        }
        let mut hits = Vec::new();
        for (section, held) in Section::ALL.iter().zip(&self.contents) {
            for group in held.content.all_groups(window, cx) {
                for item in group.items.iter().filter(|item| !item.is_silent) {
                    if let Some(rank) = rank(&query, &first, *section, &group.title, item) {
                        hits.push((
                            rank,
                            Hit {
                                section: *section,
                                item: item.id.clone(),
                                label: item.label.clone(),
                                matches: query.hits(&item.label),
                            },
                        ));
                    }
                }
            }
        }
        // The sort is stable: items with equal rank stay in the order of the
        // sections.
        hits.sort_by_key(|(rank, _)| *rank);
        hits.into_iter().map(|(_, hit)| hit).collect()
    }

    pub(super) fn take_hit(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(hit) = self.hits.get(index).cloned() else {
            return;
        };
        self.active = index;
        self.show(hit.section, Some(hit.item), window, cx);
    }

    pub(super) fn hit_row(&self, index: usize, hit: &Hit, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let ground = Ground::new(theme.radius_md);
        let label = marked(hit.label.clone(), hit.matches.clone(), cx);
        div()
            .id(("settings-hit", index))
            .px(px(10.))
            .py(px(7.))
            .flex()
            .flex_col()
            .gap(px(1.))
            .ground(if index == self.active {
                ground.rest(theme.pressed)
            } else {
                ground.hover(theme.hover)
            })
            .cursor_pointer()
            // The search field keeps the focus, so that the arrow keys still work.
            .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                window.prevent_default();
            })
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.take_hit(index, window, cx);
            }))
            .child(label.text_color(theme.text_secondary).whitespace_nowrap())
            .child(
                div()
                    .text_size(theme.text_caption)
                    .text_color(theme.text_tertiary)
                    .child(hit.section.name()),
            )
            .into_any_element()
    }
}

/// How well an item matches the search. Lower is better: text that contains the
/// search comes before text that is read like it. `first` is the first word.
fn rank(
    query: &Query,
    first: &Query,
    section: Section,
    group: &str,
    item: &Item,
) -> Option<(Found, u8)> {
    let found = query.find([
        &*item.label,
        item.words,
        section.name(),
        group,
        item.about(),
    ])?;
    let find = |text: &str| {
        let whole = query.find([text]).map(|found| (found, query));
        whole.or_else(|| Some((first.find([text])?, first)))
    };
    let label = find(&item.label).map(|(found, query)| {
        let is_at_start = query
            .hits(&item.label)
            .first()
            .is_some_and(|hit| hit.start == 0);
        (found, u8::from(!is_at_start))
    });
    let words = find(item.words).map(|(found, _)| (found, 2));
    label.into_iter().chain(words).chain([(found, 3)]).min()
}
