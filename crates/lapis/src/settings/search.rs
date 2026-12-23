//! Searches the settings by name.

use gpui::{
    AnyElement, App, ClickEvent, Context, FontWeight, SharedString, Window, div, prelude::*, px,
};
use lapis_ui::{ActiveTheme, Ground, Grounded};

use super::item::Item;
use super::{Section, SettingsLayer};

/// A search result.
#[derive(Clone)]
pub struct Hit {
    section: Section,
    item: SharedString,
    label: SharedString,
}

impl SettingsLayer {
    pub(super) fn typed(&self, cx: &App) -> SharedString {
        self.find.read(cx).value()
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
        let words: Vec<_> = query
            .split_whitespace()
            .map(plain)
            .filter(|word| !word.is_empty())
            .collect();
        if words.is_empty() {
            return Vec::new();
        }
        let mut hits = Vec::new();
        for (section, held) in Section::ALL.iter().zip(&self.contents) {
            for group in held.content.all_groups(window, cx) {
                for item in group.items.iter().filter(|item| !item.is_silent) {
                    if let Some(rank) = rank(&words, *section, &group.title, item) {
                        hits.push((
                            rank,
                            Hit {
                                section: *section,
                                item: item.id.clone(),
                                label: item.label.clone(),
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

    pub(super) fn hit_row(
        &self,
        index: usize,
        hit: &Hit,
        query: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let ground = Ground::new(theme.radius_md);
        let found = matched(&hit.label, query.trim());
        let label = match found {
            None => div().child(hit.label.clone()),
            Some(found) => div()
                .flex()
                .child(hit.label[..found.start].to_owned())
                .child(
                    div()
                        .text_color(theme.text)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(hit.label[found.clone()].to_owned()),
                )
                .child(hit.label[found.end..].to_owned()),
        };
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

/// Normalizes text for matching: ignores case, whitespace and Chinese commas.
fn plain(text: &str) -> String {
    let left_out = |letter: &char| !letter.is_whitespace() && !matches!(letter, '、' | '，');
    text.chars()
        .filter(left_out)
        .flat_map(char::to_lowercase)
        .collect()
}

/// How well an item matches the search. Lower is better.
fn rank(words: &[String], section: Section, group: &str, item: &Item) -> Option<u8> {
    let label = plain(&item.label);
    let rest = plain(&format!(
        "{} {group} {} {}",
        section.name(),
        item.words,
        item.about()
    ));
    let fits = |word: &String| label.contains(word) || rest.contains(word);
    let first = words.first()?;
    if !words.iter().all(fits) {
        return None;
    }
    Some(if label.starts_with(first) {
        0
    } else if label.contains(first) {
        1
    } else if plain(item.words).contains(first) {
        2
    } else {
        3
    })
}

/// The range of `query` in `label`, ignoring case.
fn matched(label: &str, query: &str) -> Option<std::ops::Range<usize>> {
    if query.is_empty() {
        return None;
    }
    label.char_indices().find_map(|(start, _)| {
        let mut rest = label[start..].char_indices();
        for wanted in query.chars() {
            let (_, letter) = rest.next()?;
            if !letter.to_lowercase().eq(wanted.to_lowercase()) {
                return None;
            }
        }
        let end = rest.next().map_or(label.len(), |(at, _)| start + at);
        Some(start..end)
    })
}
