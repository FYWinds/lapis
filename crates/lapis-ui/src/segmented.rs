use std::rc::Rc;

use gpui::{
    App, ElementId, FontWeight, IntoElement, KeyDownEvent, RenderOnce, SharedString, Window, div,
    prelude::*, px, relative,
};
use gpui_base::{spring, transition};

use crate::focus::{STEERED, focus_of, focus_ring};
use crate::{ActiveTheme, ComponentMeta, ComponentUse, component_meta, motion};

static META: ComponentMeta = component_meta!("Segmented");

type ChangeHandler = Rc<dyn Fn(usize, &mut Window, &mut App) + 'static>;

/// A row of mutually exclusive choices. The marker of the chosen one slides
/// to its new place. There is none while `selected` is none of them.
#[derive(IntoElement)]
pub struct Segmented {
    id: ElementId,
    items: Vec<SharedString>,
    selected: usize,
    tight: bool,
    on_change: Option<ChangeHandler>,
    usage: ComponentUse,
}

impl Segmented {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, selected: usize) -> Self {
        Self {
            id: id.into(),
            items: Vec::new(),
            selected,
            tight: false,
            on_change: None,
            usage: ComponentUse::new(&META),
        }
    }

    pub fn items(mut self, items: impl IntoIterator<Item = impl Into<SharedString>>) -> Self {
        self.items = items.into_iter().map(Into::into).collect();
        self
    }

    /// Shares out the width there is, for short labels where it is little.
    pub fn tight(mut self) -> Self {
        self.tight = true;
        self
    }

    /// Called with the index of the choice that was clicked.
    pub fn on_change(mut self, handler: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Segmented {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let count = self.items.len().max(1) as f32;
        let is_chosen = self.selected < self.items.len();
        // Without a choice the marker fades where it was.
        let place = window.use_keyed_state((self.id.clone(), "place"), cx, |_, _| 0);
        if is_chosen {
            place.update(cx, |place, _| *place = self.selected);
        }
        let place = *place.read(cx);
        let position = spring(
            (self.id.clone(), "marker"),
            place as f32,
            motion::snappy(),
            window,
            cx,
        );
        let marked = transition(
            (self.id.clone(), "marked"),
            if is_chosen { 1. } else { 0. },
            motion::fade(),
            window,
            cx,
        );
        let focus = focus_of(&self.id, window, cx).tab_stop(true);
        let ring = focus_ring(&focus, px(14.), window, cx);
        let theme = cx.theme();
        let (on_key, selected, last) = (
            self.on_change.clone(),
            self.selected,
            self.items.len().saturating_sub(1),
        );

        let (least, beside) = if self.tight { (0., 6.) } else { (48., 14.) };
        let segments = self.items.iter().enumerate().map(|(index, label)| {
            let on_change = self.on_change.clone();
            div()
                .id(index)
                .flex_1()
                .min_w(px(least))
                .h_full()
                .px(px(beside))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_color(if index == self.selected {
                    theme.text
                } else {
                    theme.text_secondary
                })
                .when(index == self.selected, |segment| {
                    segment.font_weight(FontWeight::MEDIUM)
                })
                .on_click(move |_, window, cx| {
                    if let Some(on_change) = &on_change {
                        on_change(index, window, cx);
                    }
                })
                .child(label.clone())
        });

        let control = div()
            .id(self.id)
            .relative()
            .track_focus(&focus)
            .key_context(STEERED)
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                let next = match event.keystroke.key.as_str() {
                    _ if event.keystroke.modifiers.modified() => return,
                    "left" | "up" if is_chosen => selected.saturating_sub(1),
                    "right" | "down" if is_chosen => (selected + 1).min(last),
                    "left" | "up" | "right" | "down" => place,
                    _ => return,
                };
                cx.stop_propagation();
                if next != selected
                    && let Some(on_change) = &on_key
                {
                    on_change(next, window, cx);
                }
            })
            .flex_none()
            .h(px(28.))
            .p(px(2.))
            .rounded_full()
            .bg(theme.ink(0.07))
            .text_size(theme.text_small)
            .child(
                div()
                    .relative()
                    .h_full()
                    .flex()
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .w(relative(1. / count))
                            .left(relative(position / count))
                            .rounded_full()
                            .opacity(marked)
                            .bg(theme.marker)
                            .shadow(theme.shadow_thumb()),
                    )
                    .children(segments),
            )
            .children(ring);

        let selected = self.selected;
        self.usage
            .props(|| format!("selected={selected}"))
            .tag(control)
    }
}
