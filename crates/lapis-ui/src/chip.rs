use gpui::{
    App, ClickEvent, ElementId, FontWeight, IntoElement, RenderOnce, SharedString, Window,
    prelude::*, px,
};

use crate::menu::MenuTrigger;
use crate::{
    ActiveTheme, ComponentMeta, ComponentUse, Cover, CoverArt, Icon, IconName, component_meta,
};

static META: ComponentMeta = component_meta!("Chip");

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// A tag one can choose, or that is chosen and can be taken off.
#[derive(IntoElement)]
pub struct Chip {
    id: ElementId,
    label: SharedString,
    count: Option<SharedString>,
    before: Option<IconName>,
    cover: Option<CoverArt>,
    chosen: bool,
    removable: bool,
    disabled: bool,
    held: bool,
    on_click: Option<ClickHandler>,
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
            disabled: false,
            held: false,
            on_click: None,
            usage: ComponentUse::new(&META),
        }
    }

    pub fn icon(mut self, icon: IconName) -> Self {
        self.before = Some(icon);
        self
    }

    /// Something that has a picture, which stands before its name.
    pub fn cover(mut self, art: impl Into<CoverArt>) -> Self {
        self.cover = Some(art.into());
        self
    }

    /// How much there is with this tag.
    pub fn count(mut self, count: impl Into<SharedString>) -> Self {
        self.count = Some(count.into());
        self
    }

    pub fn chosen(mut self, chosen: bool) -> Self {
        self.chosen = chosen;
        self
    }

    /// Shows that a click takes it off.
    pub fn removable(mut self) -> Self {
        self.removable = true;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl MenuTrigger for Chip {
    fn on_click(self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        Chip::on_click(self, handler)
    }

    fn showing(mut self, showing: bool) -> Self {
        self.held = showing;
        self
    }
}

impl RenderOnce for Chip {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (pressed, text, accent) = (theme.pressed, theme.text, theme.accent);
        let chosen = self.chosen;
        let cover = (self.cover).map(|art| Cover::new(art, px(20.)).radius(px(10.)));
        let mut chip = gpui_base::Button::new(self.id)
            .flex_none()
            .h(px(28.))
            .px(px(12.))
            .gap(px(5.))
            // A name of its own can be of any length.
            .when(cover.is_some(), |chip| {
                chip.pl(px(4.)).gap(px(7.)).max_w(px(200.))
            })
            .rounded_full()
            .text_size(theme.text_small)
            .whitespace_nowrap()
            .disabled(self.disabled)
            .styles(|styles| styles.disabled(|style| style.opacity(0.4)))
            .map(|chip| {
                if chosen {
                    chip.bg(theme.accent_soft)
                        .text_color(accent)
                        .font_weight(FontWeight::MEDIUM)
                } else {
                    chip.bg(if self.held { pressed } else { theme.hover })
                        .text_color(theme.text_secondary)
                }
            })
            // Without one while it is chosen, it would not notice that the
            // pointer leaves, and stay bright.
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
        if let Some(on_click) = self.on_click {
            chip = chip.on_click(on_click);
        }
        let label = self.label;
        self.usage
            .props(|| format!("chosen={chosen}"))
            .text(|| label)
            .tag(chip)
    }
}
