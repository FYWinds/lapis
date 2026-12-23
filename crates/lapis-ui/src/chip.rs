use gpui::{
    App, ElementId, FontWeight, IntoElement, RenderOnce, SharedString, Window, prelude::*, px,
};

use crate::press::{Manner, manner};
use crate::{
    ActiveTheme, ComponentMeta, ComponentUse, Cover, CoverArt, Icon, IconName, component_meta,
};

static META: ComponentMeta = component_meta!("Chip");

/// A tag that can be selected, or a selected one that can be removed.
#[derive(IntoElement)]
pub struct Chip {
    id: ElementId,
    label: SharedString,
    count: Option<SharedString>,
    before: Option<IconName>,
    cover: Option<CoverArt>,
    chosen: bool,
    removable: bool,
    manner: Manner,
    usage: ComponentUse,
}

impl Chip {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            count: None,
            before: None,
            cover: None,
            chosen: false,
            removable: false,
            manner: Manner::default(),
            usage: ComponentUse::new(&META),
        }
    }

    pub fn icon(mut self, icon: IconName) -> Self {
        self.before = Some(icon);
        self
    }

    /// Shows a cover before the label.
    pub fn cover(mut self, art: impl Into<CoverArt>) -> Self {
        self.cover = Some(art.into());
        self
    }

    /// Number of items with this tag.
    pub fn count(mut self, count: impl Into<SharedString>) -> Self {
        self.count = Some(count.into());
        self
    }

    pub fn chosen(mut self, chosen: bool) -> Self {
        self.chosen = chosen;
        self
    }

    /// Shows a cross to indicate that a click removes the chip.
    pub fn removable(mut self) -> Self {
        self.removable = true;
        self
    }

    manner!();
}

impl RenderOnce for Chip {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (pressed, text, accent) = (theme.pressed, theme.text, theme.accent);
        let chosen = self.chosen;
        let cover = (self.cover).map(|art| Cover::new(art, px(20.)).radius(px(10.)));
        let chip = gpui_base::Button::new(self.id.clone())
            .flex_none()
            .h(px(28.))
            .px(px(12.))
            .gap(px(5.))
            // Chips with a cover show names, which can be of any length.
            .when(cover.is_some(), |chip| {
                chip.pl(px(4.)).gap(px(7.)).max_w(px(200.))
            })
            .rounded_full()
            .text_size(theme.text_small)
            .whitespace_nowrap()
            .styles(|styles| styles.disabled(|style| style.opacity(0.4)))
            .map(|chip| {
                if chosen {
                    chip.bg(theme.accent_soft)
                        .text_color(accent)
                        .font_weight(FontWeight::MEDIUM)
                } else {
                    chip.bg(if self.manner.held {
                        pressed
                    } else {
                        theme.hover
                    })
                    .text_color(theme.text_secondary)
                }
            })
            // Set a hover style even when selected. Without one the chip does
            // not notice the pointer leaving and stays highlighted.
            .hover(move |style| {
                if chosen {
                    style
                } else {
                    style.bg(pressed).text_color(text)
                }
            })
            .children(self.before.map(|icon| Icon::new(icon).size(px(13.))))
            .children(cover)
            .child(gpui::div().min_w_0().truncate().child(self.label.clone()))
            .children(self.count.map(|count| {
                gpui::div()
                    .text_size(theme.text_caption)
                    .font_weight(FontWeight::NORMAL)
                    .map(|line| {
                        if chosen {
                            line.opacity(0.75)
                        } else {
                            line.text_color(theme.text_tertiary)
                        }
                    })
                    .child(count)
            }))
            .children(
                self.removable
                    .then(|| Icon::new(IconName::X).size(px(12.)).color(accent)),
            );
        let chip = self.manner.apply(&self.id, chip, None, px(14.), window, cx);
        let label = self.label;
        self.usage
            .props(|| format!("chosen={chosen}"))
            .text(|| label)
            .tag(chip)
    }
}
