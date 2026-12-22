//! Finds things to set by what they are called.

use gpui::{
    AnyElement, App, ClickEvent, Context, FontWeight, SharedString, Window, div, prelude::*, px,
};
use lapis_ui::ActiveTheme;

use super::item::Item;
use super::{Section, SettingsLayer};

/// What the search has found.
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
        // The field tells of its cursor as well.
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
        // Stable: equally good ones stay in the order of the sections.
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
        let hover = theme.hover;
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
            .rounded(theme.radius_md)
            .cursor_pointer()
            .map(|row| {
                if index == self.active {
                    row.bg(theme.pressed)
                } else {
                    row.hover(move |style| style.bg(hover))
                }
            })
            // The search keeps the keyboard, so that the arrows go on.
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

/// Without what one might type differently.
fn plain(text: &str) -> String {
    let left_out = |letter: &char| !letter.is_whitespace() && !matches!(letter, '、' | '，');
    text.chars()
        .filter(left_out)
        .flat_map(char::to_lowercase)
        .collect()
}

/// How well an item fits what is searched for; less is better.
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

/// Where `query` is in `label`, whatever the case.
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

#[cfg(test)]
mod tests {
    use super::*;

    fn item(label: &'static str, words: &'static str) -> Item {
        Item::row(label, label, |_, _| div()).words(words)
    }

    #[test]
    fn the_name_counts_more_than_what_else_it_is_called() {
        let rank = |query: &str, item: &Item| {
            let words: Vec<_> = query.split_whitespace().map(plain).collect();
            super::rank(&words, Section::Look, "", item)
        };
        let theme = item("深色、浅色", "主题 夜间 模式");
        assert_eq!(rank("深色浅色", &theme), Some(0));
        assert_eq!(rank("浅色", &theme), Some(1));
        assert_eq!(rank("夜间", &theme), Some(2));
        // Every word has to be somewhere, the name of the section included.
        assert_eq!(rank("外观 夜间", &theme), Some(3));
        assert_eq!(rank("夜间 字体", &theme), None);
    }

    #[test]
    fn what_was_found_is_marked_whatever_its_case() {
        assert_eq!(matched("Hi-Res 音质", "hi-res"), Some(0..6));
        assert_eq!(matched("显示桌面歌词", "歌词"), Some(12..18));
        assert_eq!(matched("主色", "颜色"), None);
        assert_eq!(matched("主色", ""), None);
    }
}
