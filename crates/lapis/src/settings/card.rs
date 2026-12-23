//! Draws the groups of a section as cards.

use gpui::{
    AnyElement, Bounds, Context, ElementId, FontWeight, IntoElement, Pixels, SharedString, Window,
    canvas, div, prelude::*, px,
};
use gpui_base::Easing;
use lapis_store::Settings;
use lapis_ui::{ActiveTheme, IconButton, IconName, focus, motion};

use super::item::{Form, Group, Item};
use super::put_back::usual;
use super::{Jump, LIT, SettingsLayer, parts};
use crate::text::common;

impl SettingsLayer {
    pub(super) fn group(
        &self,
        index: usize,
        group: Group,
        now: &Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let is_headed = !group.title.is_empty() || group.tools.is_some();
        let headed = is_headed.then(|| {
            div()
                .min_h(px(28.))
                .mb(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(group.title.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .text_size(theme.text_small)
                        .text_color(theme.text_tertiary)
                        .child(group.note.clone()),
                )
                .children(group.tools)
        });
        let (radius, card) = (theme.radius_lg, theme.ink(0.04));
        let has_head = group.head.is_some();
        let items: Vec<_> = group
            .items
            .into_iter()
            .enumerate()
            .map(|(at, item)| self.item(item, at > 0 || has_head, now, window, cx))
            .collect();
        div()
            .flex_none()
            .when(index > 0, |group| {
                group.mt(px(if is_headed { 24. } else { 14. }))
            })
            .children(headed)
            .child(
                div()
                    .rounded(radius)
                    .bg(card)
                    .overflow_hidden()
                    .children(group.head)
                    .children(items),
            )
    }

    fn item(
        &self,
        item: Item,
        has_line: bool,
        now: &Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_block = matches!(item.form, Form::Block | Form::Flush);
        let is_changed = item.is_changed(now, usual());
        let lit = self
            .jump
            .as_ref()
            .filter(|jump| jump.item == item.id)
            .map(|jump| self.lit(jump, window, cx));
        let undo = (is_changed && !is_block).then(|| self.undo(&item));
        let holds = focus::focus_of(
            &ElementId::from(SharedString::from(format!("holds-{}", item.id))),
            window,
            cx,
        );
        let reveal =
            (self.tabbed.get() && holds.contains_focused(window, cx)).then(|| self.reveal(cx));
        let about = item.about().clone();
        let content = (item.draw)(window, cx);
        let theme = cx.theme();
        let row = ElementId::from(SharedString::from(format!("setting-{}", item.id)));
        let content = if is_block {
            div()
                .when(item.form == Form::Block, |block| block.p(px(16.)))
                .child(content)
                .into_any_element()
        } else {
            let (height, room) = match item.form {
                Form::LowLine => (46., 6.),
                _ => (50., 8.),
            };
            div()
                .min_h(px(height))
                .px(px(16.))
                .py(px(room))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .mr(px(8.))
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .child(item.label.clone()),
                        )
                        .when(!about.is_empty(), |words| {
                            words.child(
                                div()
                                    .line_height(gpui::relative(1.45))
                                    .text_size(theme.text_small)
                                    .text_color(if item.trouble.is_some() {
                                        theme.danger
                                    } else {
                                        theme.text_tertiary
                                    })
                                    .child(about),
                            )
                        }),
                )
                .children(undo)
                .child(content)
                .into_any_element()
        };
        div()
            .id(row)
            .group("setting")
            .relative()
            .track_focus(&holds)
            .children(has_line.then(|| {
                div()
                    .absolute()
                    .top_0()
                    .left(px(16.))
                    .right(px(16.))
                    .h(px(1.))
                    .bg(theme.divider)
            }))
            .child(
                div()
                    .when(item.is_dim, |content| {
                        // Focus can still move through the item with Tab, but
                        // other keys do nothing.
                        content.opacity(0.4).capture_key_down(|event, _, cx| {
                            if !matches!(event.keystroke.key.as_str(), "tab" | "escape") {
                                cx.stop_propagation();
                            }
                        })
                    })
                    .child(content)
                    .when(item.is_dim, |content| {
                        // Covers the controls so that they cannot be clicked. The
                        // wheel still scrolls the page.
                        let cover = div().absolute().inset_0();
                        content.child(cover.block_mouse_except_scroll())
                    }),
            )
            .children(lit)
            .children(reveal)
    }

    /// Scrolls the item it is placed in into view after keyboard navigation.
    fn reveal(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        const AROUND: f32 = 12.;
        let (scroll, tabbed, this) = (self.scroll.clone(), self.tabbed.clone(), cx.weak_entity());
        canvas(
            move |bounds: Bounds<Pixels>, window, _| {
                if !tabbed.replace(false) {
                    return;
                }
                let view = scroll.bounds();
                let above = (view.top() + px(AROUND) - bounds.top()).max(px(0.));
                let below = (bounds.bottom() + px(AROUND) - view.bottom()).max(px(0.));
                let by = if above > px(0.) { above } else { -below };
                if by == px(0.) {
                    return;
                }
                let mut offset = scroll.offset();
                offset.y = (offset.y + by).clamp(-scroll.max_offset().y, px(0.));
                scroll.set_offset(offset);
                window.on_next_frame(move |_, cx| {
                    let _ = this.update(cx, |_, cx| cx.notify());
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    /// The reset button in front of the control, visible on hover.
    fn undo(&self, item: &Item) -> impl IntoElement + use<> {
        let (settings, undo) = (item.settings.clone(), item.undo.clone());
        let button = IconButton::new(
            SharedString::from(format!("undo-{}", item.id)),
            IconName::Undo,
        )
        .size(px(28.))
        .icon_size(px(14.))
        .tooltip(common::reset())
        .on_click(move |_, window, cx| match &undo {
            Some(undo) => undo(window, cx),
            None => parts::change(cx, |now| {
                for setting in &settings {
                    setting.copy(usual(), now);
                }
            }),
        });
        div()
            .flex_none()
            .opacity(0.)
            .group_hover("setting", |style| style.opacity(1.))
            .child(button)
    }

    /// Scrolls the item that was searched for into view and highlights it for a
    /// while.
    fn lit(&self, jump: &Jump, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // Stays fully visible for just over half the time, then fades out.
        const STAYS: f32 = 0.55;
        let gone = if !jump.is_lit {
            1.
        } else if cx.reduce_motion() {
            0.
        } else {
            motion::since(jump.since, LIT, Easing::Linear, window, cx)
        };
        let gone = Easing::EaseIn.sample(((gone - STAYS) / (1. - STAYS)).max(0.));
        let theme = cx.theme();
        let (scroll, is_there) = (self.scroll.clone(), jump.is_there.clone());
        let this = cx.weak_entity();
        div()
            .absolute()
            // Keeps clear of the rounded corners of the card.
            .inset(px(4.))
            .rounded(theme.radius_md)
            .opacity(1. - gone)
            .bg(theme.accent_soft)
            .child(
                div()
                    .absolute()
                    .left(px(4.))
                    .top(px(8.))
                    .bottom(px(8.))
                    .w(px(3.))
                    .rounded_full()
                    .bg(theme.accent),
            )
            .child(
                canvas(
                    move |bounds: Bounds<Pixels>, window, _| {
                        if is_there.replace(true) {
                            return;
                        }
                        let view = scroll.bounds();
                        let off = bounds.center().y - view.center().y;
                        let mut offset = scroll.offset();
                        offset.y = (offset.y - off).clamp(-scroll.max_offset().y, px(0.));
                        scroll.set_offset(offset);
                        // This frame still uses the old scroll offset.
                        window.on_next_frame(move |_, cx| {
                            let _ = this.update(cx, |_, cx| cx.notify());
                        });
                    },
                    |_, _, _, _| {},
                )
                .size_full(),
            )
            .into_any_element()
    }
}
