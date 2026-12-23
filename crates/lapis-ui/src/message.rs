use gpui::{
    AnyElement, App, FontWeight, IntoElement, Pixels, RenderOnce, SharedString, Window, div,
    prelude::*, px,
};

use crate::{
    ActiveTheme, Button, ComponentMeta, ComponentUse, Icon, IconName, component_meta, metrics,
    window_size,
};

static META: ComponentMeta = component_meta!("Message");

/// How much room a [`Message`] stands in for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Room {
    /// A list or a section.
    #[default]
    Block,
    Page,
    /// What is left of a page below something so high.
    Below(Pixels),
    /// One line in the place of a section.
    Line,
}

/// What stands in for content: nothing here, it failed, no network, signed
/// out. It says what happened and what one can do.
#[derive(IntoElement)]
pub struct Message {
    icon: IconName,
    title: SharedString,
    text: Option<SharedString>,
    actions: Vec<AnyElement>,
    room: Room,
    usage: ComponentUse,
}

impl Message {
    #[track_caller]
    pub fn new(icon: IconName, title: impl Into<SharedString>) -> Self {
        Self {
            icon,
            title: title.into(),
            text: None,
            actions: Vec::new(),
            room: Room::default(),
            usage: ComponentUse::new(&META),
        }
    }

    pub fn text(mut self, text: impl Into<SharedString>) -> Self {
        self.text = Some(text.into());
        self
    }

    pub fn action(mut self, button: Button) -> Self {
        self.actions.push(button.into_any_element());
        self
    }

    /// Stands right below what is above it.
    pub fn block(mut self) -> Self {
        self.room = Room::Block;
        self
    }

    /// Stands in the middle of the whole page.
    pub fn page(mut self) -> Self {
        self.room = Room::Page;
        self
    }

    /// Stands in the middle of the page, whose header takes so much of it.
    pub fn below(mut self, header: Pixels) -> Self {
        self.room = Room::Below(header);
        self
    }

    /// A single line, for a part of a page that has nothing to show.
    pub fn line(mut self) -> Self {
        self.room = Room::Line;
        self
    }
}

impl RenderOnce for Message {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let height = match self.room {
            Room::Line => {
                let words = div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(self.title.clone()),
                    )
                    .children(self.text.map(|text| {
                        div()
                            .text_size(theme.text_small)
                            .text_color(theme.text_secondary)
                            .child(text)
                    }));
                let line = div()
                    .w_full()
                    .px(px(16.))
                    .py(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .rounded(theme.radius_lg)
                    .bg(theme.ink(0.05))
                    .child(
                        Icon::new(self.icon)
                            .size(px(18.))
                            .color(theme.text_tertiary),
                    )
                    .child(words)
                    .children(self.actions);
                let title = self.title;
                return self.usage.text(|| title).tag(line);
            }
            Room::Block => px(220.),
            Room::Page => {
                window_size(window, cx).height - px(metrics::TOP_BAR + metrics::BAR_ROOM + 24.)
            }
            Room::Below(header) => {
                let page =
                    window_size(window, cx).height - px(metrics::TOP_BAR + metrics::BAR_ROOM + 24.);
                (page - header).max(px(220.))
            }
        };
        let message = div()
            .w_full()
            .min_h(height)
            .px(px(24.))
            .py(px(32.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .child(
                Icon::new(self.icon)
                    .size(px(28.))
                    .color(theme.text_tertiary),
            )
            .child(
                div()
                    .max_w(px(420.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_center()
                            .text_size(theme.text_emphasis)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.title.clone()),
                    )
                    .children(self.text.map(|text| {
                        div()
                            .text_center()
                            .text_color(theme.text_secondary)
                            .child(text)
                    })),
            )
            .when(!self.actions.is_empty(), |message| {
                message.child(div().mt(px(4.)).flex().gap(px(8.)).children(self.actions))
            });
        let title = self.title;
        self.usage.text(|| title).tag(message)
    }
}
