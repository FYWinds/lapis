use std::rc::Rc;

use gpui::{
    App, ElementId, FontWeight, IntoElement, RenderOnce, SharedString, Window, div, prelude::*, px,
    relative,
};
use gpui_base::spring;

use crate::{ActiveTheme, ComponentMeta, ComponentUse, component_meta, motion};

static META: ComponentMeta = component_meta!("Segmented");

type ChangeHandler = Rc<dyn Fn(usize, &mut Window, &mut App) + 'static>;

/// A row of mutually exclusive choices. The marker of the chosen one slides
/// to its new place.
#[derive(IntoElement)]
pub struct Segmented {
    id: ElementId,
    items: Vec<SharedString>,
    selected: usize,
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
            on_change: None,
            usage: ComponentUse::new(&META),
        }
    }

    pub fn items(mut self, items: impl IntoIterator<Item = impl Into<SharedString>>) -> Self {
        self.items = items.into_iter().map(Into::into).collect();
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
        let position = spring(
            (self.id.clone(), "marker"),
            self.selected as f32,
            motion::snappy(),
            window,
            cx,
        );
        let theme = cx.theme();

        let segments = self.items.iter().enumerate().map(|(index, label)| {
            let on_change = self.on_change.clone();
            div()
                .id(index)
                .flex_1()
                .min_w(px(64.))
                .h_full()
                .px(px(14.))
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
            .flex_none()
            .h(px(32.))
            .p(px(3.))
            .rounded_full()
            .bg(theme.hover)
            .text_size(theme.text_body)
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
                            .bg(theme.marker)
                            .shadow(theme.shadow_thumb()),
                    )
                    .children(segments),
            );

        let selected = self.selected;
        self.usage
            .props(|| format!("selected={selected}"))
            .tag(control)
    }
}
