//! A picker for tags grouped by category. It is shown in a popover, which stays
//! open while the user picks several.

use std::sync::Arc;

use gpui::{Context, EventEmitter, IntoElement, Render, SharedString, Window, div, prelude::*, px};
use lapis_ui::format::thousands;
use lapis_ui::{ActiveTheme, Chip};

use crate::text::common;

pub struct PickerGroup {
    pub name: Arc<str>,
    /// Tags with the number of items under each, if known.
    pub tags: Vec<(Arc<str>, Option<usize>)>,
}

pub struct TagPicker {
    groups: Vec<PickerGroup>,
    picked: Vec<Arc<str>>,
    /// Maximum number of picked tags. The others are disabled once it is reached.
    most: usize,
}

/// Emitted when the picked tags change.
pub struct PickedTags;

impl EventEmitter<PickedTags> for TagPicker {}

impl TagPicker {
    pub fn new(picked: Vec<Arc<str>>, most: usize) -> Self {
        Self {
            groups: Vec::new(),
            picked,
            most,
        }
    }

    pub fn set_groups(&mut self, groups: Vec<PickerGroup>, cx: &mut Context<Self>) {
        self.groups = groups;
        cx.notify();
    }

    /// In the order they were picked in.
    pub fn picked(&self) -> &[Arc<str>] {
        &self.picked
    }

    pub fn toggle(&mut self, tag: &Arc<str>, cx: &mut Context<Self>) {
        match self.picked.iter().position(|picked| picked == tag) {
            Some(at) => {
                self.picked.remove(at);
            }
            None if self.picked.len() < self.most => self.picked.push(tag.clone()),
            None => return,
        }
        cx.emit(PickedTags);
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.picked.clear();
        cx.emit(PickedTags);
        cx.notify();
    }
}

impl Render for TagPicker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let is_full = self.picked.len() >= self.most;
        let panel = div()
            .w(px(500.))
            .py(px(14.))
            .px(px(16.))
            .flex()
            .flex_col()
            .gap(px(10.));
        if self.groups.is_empty() {
            let waiting = div()
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .child(common::loading());
            return panel.child(waiting);
        }
        let (small, quiet) = (theme.text_small, theme.text_tertiary);
        panel.children(self.groups.iter().map(|group| {
            let chips = group.tags.iter().map(|(tag, count)| {
                let is_picked = self.picked.contains(tag);
                let name = SharedString::from(tag.clone());
                let picked = tag.clone();
                let chip = Chip::new(name.clone(), name)
                    .chosen(is_picked)
                    .disabled(is_full && !is_picked)
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(&picked, cx)));
                match count {
                    Some(count) => chip.count(thousands(*count)),
                    None => chip,
                }
            });
            div()
                .flex()
                .child(
                    div()
                        .flex_none()
                        .w(px(76.))
                        .h(px(28.))
                        .flex()
                        .items_center()
                        .text_size(small)
                        .text_color(quiet)
                        .child(SharedString::from(group.name.clone())),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_wrap()
                        .gap(px(6.))
                        .children(chips),
                )
        }))
    }
}
