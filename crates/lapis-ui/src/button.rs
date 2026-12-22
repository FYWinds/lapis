use std::rc::Rc;

use gpui::{
    App, ClickEvent, CursorStyle, ElementId, FocusHandle, FontWeight, Hsla, IntoElement, Pixels,
    RenderOnce, SharedString, Window, div, prelude::*, px, transparent_black,
};

use crate::floating::{self, TipAnchor};
use crate::focus::{PRESSED, focus_of, focus_ring};
use crate::{ActiveTheme, ComponentMeta, ComponentUse, Icon, IconName, Spinner, component_meta};

static BUTTON: ComponentMeta = component_meta!("Button");
static LARGE_BUTTON: ComponentMeta = component_meta!("LargeButton");
static ICON_BUTTON: ComponentMeta = component_meta!("IconButton");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ButtonVariant {
    /// A quiet surface.
    #[default]
    Secondary,
    /// The one action a view wants taken.
    Primary,
    /// No surface until hovered.
    Ghost,
    /// An action that destroys something.
    Danger,
}

pub(crate) type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// Background at rest, hovered and pressed, and the ink on it.
fn palette(variant: ButtonVariant, cx: &App) -> (Hsla, Hsla, Hsla, Hsla) {
    let theme = cx.theme();
    match variant {
        ButtonVariant::Secondary => (theme.hover, theme.pressed, theme.border_strong, theme.text),
        ButtonVariant::Primary => (
            theme.accent,
            theme.accent_hover,
            theme.accent_pressed,
            theme.on_accent,
        ),
        ButtonVariant::Ghost => (transparent_black(), theme.hover, theme.pressed, theme.text),
        ButtonVariant::Danger => {
            let danger = theme.danger;
            let shade = |delta: f32| Hsla {
                l: (danger.l + delta).clamp(0., 1.),
                ..danger
            };
            (danger, shade(0.06), shade(-0.06), theme.on_accent)
        }
    }
}

/// How faded a control is that would work with an account.
pub(crate) const LOCKED: f32 = 0.4;

/// What buttons of every shape do the same: the ring of the focus, what they
/// say about themselves, and what a click does.
#[derive(Default)]
struct Manner {
    tooltip: Option<SharedString>,
    locked: Option<SharedString>,
    held: bool,
    disabled: bool,
    anchor: Option<TipAnchor>,
    focus: Option<FocusHandle>,
    on_click: Option<ClickHandler>,
}

impl Manner {
    /// `hover` and `pressed` are the backgrounds.
    fn apply(
        self,
        id: &ElementId,
        button: gpui_base::Button,
        (hover, pressed): (Hsla, Hsla),
        radius: Pixels,
        window: &mut Window,
        cx: &mut App,
    ) -> impl IntoElement + use<> {
        let focus = self.focus.unwrap_or_else(|| focus_of(id, window, cx));
        let anchor = self.anchor.unwrap_or_default();
        let mut button = button
            .relative()
            .track_focus(&focus)
            .key_context(PRESSED)
            .disabled(self.disabled)
            .children(focus_ring(&focus, radius, window, cx));
        button = if self.locked.is_some() {
            button.opacity(LOCKED).cursor(CursorStyle::Arrow)
        } else {
            button
                .when(!self.disabled, |button| button.cursor_pointer())
                .hover(move |style| style.bg(hover))
                .active(move |style| style.bg(pressed))
        };
        let tip = self.locked.clone().or(self.tooltip);
        if let Some(text) = tip.filter(|_| !self.held && !self.disabled) {
            let (id, at) = (id.clone(), anchor.clone());
            button = button.on_hover(move |hovered, window, cx| {
                floating::hover_tip(&id, at.bounds(), &text, *hovered, window, cx);
            });
        }
        if let Some(why) = self.locked {
            let (id, at) = (id.clone(), anchor.clone());
            button = button.on_click(move |_, window, cx| {
                floating::flash_tip(&id, at.bounds(), why.clone(), window, cx);
            });
        } else if let Some(on_click) = self.on_click {
            button = button.on_click(move |event, window, cx| on_click(event, window, cx));
        }
        floating::measured(button, anchor.cell())
    }
}

/// The setters both buttons have.
macro_rules! manner {
    () => {
        /// What the button does, shown when the pointer rests on it.
        pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
            self.manner.tooltip = Some(text.into());
            self
        }

        /// Looks pressed and says nothing, while what it opened is showing.
        pub fn held(mut self, held: bool) -> Self {
            self.manner.held = held;
            self
        }

        pub fn disabled(mut self, disabled: bool) -> Self {
            self.manner.disabled = disabled;
            self
        }

        /// There is a reason why it does nothing now. It is faded then, and
        /// says the reason instead of what it is for; a click says it at once
        /// and does nothing else.
        pub fn locked(mut self, why: Option<SharedString>) -> Self {
            self.manner.locked = why;
            self
        }

        /// Where it stands, to have it say something with [`TipAnchor::flash`].
        pub fn anchor(mut self, anchor: &TipAnchor) -> Self {
            self.manner.anchor = Some(anchor.clone());
            self
        }

        /// The focus it has, for whoever wants to put it there.
        pub fn focus(mut self, focus: &FocusHandle) -> Self {
            self.manner.focus = Some(focus.clone());
            self
        }

        pub fn on_click(
            mut self,
            handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        ) -> Self {
            self.manner.on_click = Some(Rc::new(handler));
            self
        }
    };
}

/// A push button with a text label and an optional icon before it.
#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: SharedString,
    icon: Option<IconName>,
    icon_after: Option<IconName>,
    variant: ButtonVariant,
    selected: bool,
    small: bool,
    large: bool,
    muted: bool,
    is_round: bool,
    is_lit: bool,
    min_width: Option<Pixels>,
    manner: Manner,
    usage: ComponentUse,
}

impl Button {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            icon_after: None,
            variant: ButtonVariant::default(),
            selected: false,
            small: false,
            large: false,
            muted: false,
            is_round: false,
            is_lit: false,
            min_width: None,
            manner: Manner::default(),
            usage: ComponentUse::new(&BUTTON),
        }
    }

    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    /// An icon behind the words, for one that leads on.
    pub fn icon_after(mut self, icon: IconName) -> Self {
        self.icon_after = Some(icon);
        self
    }

    pub fn variant(mut self, variant: ButtonVariant) -> Self {
        self.variant = variant;
        self
    }

    /// Marks the button as the chosen one of a group.
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Lower, with smaller words.
    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }

    /// Higher, with larger words, for a page that has nothing else on it.
    pub fn large(mut self) -> Self {
        self.large = true;
        self
    }

    /// Its words are as quiet as those around it.
    pub fn muted(mut self) -> Self {
        self.muted = true;
        self
    }

    /// With round ends.
    pub fn round(mut self) -> Self {
        self.is_round = true;
        self
    }

    /// What it stands for is on: it takes the accent colour.
    pub fn lit(mut self, lit: bool) -> Self {
        self.is_lit = lit;
        self
    }

    /// Whether it is what the view around it is for.
    pub(crate) fn is_main(&self) -> bool {
        matches!(self.variant, ButtonVariant::Primary | ButtonVariant::Danger)
    }

    /// What a click does, unless it does nothing now.
    pub(crate) fn handler(&self) -> Option<ClickHandler> {
        let manner = &self.manner;
        if manner.disabled || manner.locked.is_some() {
            return None;
        }
        manner.on_click.clone()
    }

    pub fn min_width(mut self, width: Pixels) -> Self {
        self.min_width = Some(width);
        self
    }

    manner!();
}

impl RenderOnce for Button {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (background, hover, pressed, ink) = palette(self.variant, cx);
        let theme = cx.theme();
        let (accent, on_accent, radius) = (theme.accent, theme.on_accent, theme.radius_md);
        let background = if self.is_lit && self.variant == ButtonVariant::Secondary {
            theme.accent_soft
        } else {
            background
        };
        let (height, padding, text) = if self.small {
            (28., 12., theme.text_small)
        } else if self.large {
            (40., 20., theme.text_of(14.))
        } else {
            (32., 14., theme.text_body)
        };
        let radius = if self.is_round {
            px(height / 2.)
        } else if self.large {
            px(10.)
        } else {
            radius
        };

        // Round ones stand among other quiet things.
        let quiet = self.is_round && self.variant == ButtonVariant::Ghost;
        let ink = match self.variant {
            _ if self.is_lit => accent,
            ButtonVariant::Secondary | ButtonVariant::Ghost if self.is_round => {
                theme.text_secondary
            }
            _ => ink,
        };
        let button = gpui_base::Button::new(self.id.clone())
            .flex_none()
            .h(px(height))
            .px(px(padding))
            .gap(px(if self.icon_after.is_some() { 4. } else { 7. }))
            // As wide as a quiet select, which stands beside it.
            .when(quiet && self.icon_after.is_some(), |button| {
                button.pl(px(10.)).pr(px(6.))
            })
            .when_some(self.min_width, |button, width| button.min_w(width))
            .rounded(radius)
            .text_size(text)
            .font_weight(if quiet {
                FontWeight::NORMAL
            } else {
                FontWeight::MEDIUM
            })
            .text_color(if quiet || self.muted {
                theme.text_secondary
            } else {
                ink
            })
            .bg(if self.manner.held {
                pressed
            } else {
                background
            })
            .selected(self.selected)
            .styles(move |styles| {
                styles
                    .selected(move |style| style.bg(accent).text_color(on_accent))
                    .disabled(|style| style.opacity(0.4))
            })
            .children(self.icon.map(|icon| Icon::new(icon).size(px(15.))))
            .child(self.label.clone())
            .children(
                self.icon_after
                    .map(|icon| Icon::new(icon).size(px(if quiet { 13. } else { 16. }))),
            );
        let (disabled, locked) = (self.manner.disabled, self.manner.locked.is_some());
        let button = self
            .manner
            .apply(&self.id, button, (hover, pressed), radius, window, cx);

        let (variant, selected, label) = (self.variant, self.selected, self.label);
        self.usage
            .props(|| {
                format!(
                    "variant={variant:?} selected={selected} disabled={disabled} locked={locked}"
                )
            })
            .text(|| label)
            .tag(button)
    }
}

/// A round button that shows only an icon.
#[derive(IntoElement)]
pub struct IconButton {
    id: ElementId,
    icon: IconName,
    variant: ButtonVariant,
    size: Pixels,
    icon_size: Option<Pixels>,
    color: Option<Hsla>,
    manner: Manner,
    usage: ComponentUse,
}

impl IconButton {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, icon: IconName) -> Self {
        Self {
            id: id.into(),
            icon,
            variant: ButtonVariant::Ghost,
            size: px(32.),
            icon_size: None,
            color: None,
            manner: Manner::default(),
            usage: ComponentUse::new(&ICON_BUTTON),
        }
    }

    pub fn variant(mut self, variant: ButtonVariant) -> Self {
        self.variant = variant;
        self
    }

    /// Diameter of the button. The icon is half of it unless set.
    pub fn size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }

    pub fn icon_size(mut self, size: Pixels) -> Self {
        self.icon_size = Some(size);
        self
    }

    /// Colour of the icon; the variant decides it otherwise.
    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    manner!();
}

impl RenderOnce for IconButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (background, hover, pressed, ink) = palette(self.variant, cx);
        let theme = cx.theme();
        let quiet = self.variant == ButtonVariant::Ghost && self.color.is_none();
        let ink = self
            .color
            .unwrap_or(if quiet { theme.text_secondary } else { ink });
        // Under the pointer it is as clear as text.
        let lit = quiet && self.manner.locked.is_none() && !self.manner.disabled;
        let icon = Icon::new(self.icon)
            .size(self.icon_size.unwrap_or(self.size * 0.5))
            .color(ink)
            .when(lit, |icon| icon.hovered(GROUP, theme.text));

        let button = gpui_base::Button::new(self.id.clone())
            .group(GROUP)
            .flex_none()
            .size(self.size)
            .rounded_full()
            .bg(if self.manner.held {
                pressed
            } else {
                background
            })
            .styles(|styles| styles.disabled(|style| style.opacity(0.35)))
            .child(icon);
        let tooltip = self.manner.tooltip.clone();
        let radius = self.size / 2.;
        let button = self
            .manner
            .apply(&self.id, button, (hover, pressed), radius, window, cx);

        let (icon, variant) = (self.icon, self.variant);
        self.usage
            .props(|| format!("icon={icon:?} variant={variant:?}"))
            .text(|| tooltip.unwrap_or_default())
            .tag(button)
    }
}

/// What the icon of an [`IconButton`] goes by to know the pointer is there.
const GROUP: &str = "lapis-icon-button";

/// A large round button: an icon, or words with an icon after them. For the few
/// things a page is there for.
#[derive(IntoElement)]
pub struct LargeButton {
    id: ElementId,
    icon: IconName,
    label: Option<SharedString>,
    narrow: bool,
    lit: bool,
    grown: f32,
    waits: bool,
    manner: Manner,
    usage: ComponentUse,
}

impl LargeButton {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, icon: IconName) -> Self {
        Self {
            id: id.into(),
            icon,
            label: None,
            narrow: false,
            lit: false,
            grown: 1.,
            waits: false,
            manner: Manner::default(),
            usage: ComponentUse::new(&LARGE_BUTTON),
        }
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// With less room beside the words.
    pub fn narrow(mut self, narrow: bool) -> Self {
        self.narrow = narrow;
        self
    }

    /// In the accent colour, for something that is so.
    pub fn lit(mut self, lit: bool) -> Self {
        self.lit = lit;
        self
    }

    /// The size of the icon, `1` when it is at rest.
    pub fn grown(mut self, grown: f32) -> Self {
        self.grown = grown;
        self
    }

    /// Turns in place of the icon and does nothing, until what was asked for
    /// is there.
    pub fn waits(mut self, waits: bool) -> Self {
        self.waits = waits;
        self.manner.disabled = waits;
        self
    }

    manner!();
}

impl RenderOnce for LargeButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (ground, ink) = if self.lit {
            (theme.accent_soft, theme.accent)
        } else {
            (theme.ink(0.07), theme.text)
        };
        let (hover, pressed) = (theme.ink(0.13), theme.ink(0.18));
        let side = if self.label.is_some() { 18. } else { 21. };
        let (before, after) = if self.narrow { (16., 14.) } else { (24., 20.) };
        let sign = if self.waits {
            Spinner::new(px(side), ink).into_any_element()
        } else {
            // It grows about its middle and moves nothing around it.
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(side))
                .child(Icon::new(self.icon).size(px(side * self.grown)).color(ink))
                .into_any_element()
        };
        let button = gpui_base::Button::new(self.id.clone())
            .flex_none()
            .h(px(52.))
            .rounded(px(26.))
            .bg(if self.manner.held { pressed } else { ground })
            .text_size(theme.text_emphasis)
            .font_weight(FontWeight::MEDIUM)
            .text_color(ink)
            .styles(|styles| styles.disabled(|style| style.opacity(0.6)))
            .map(|button| match self.label.clone() {
                Some(label) => button
                    .gap(px(10.))
                    .pl(px(before))
                    .pr(px(after))
                    .child(label),
                None => button.w(px(52.)),
            })
            .child(sign);
        let tooltip = self.manner.tooltip.clone();
        let button = self
            .manner
            .apply(&self.id, button, (hover, pressed), px(26.), window, cx);
        let (icon, waits) = (self.icon, self.waits);
        self.usage
            .props(|| format!("icon={icon:?} waits={waits}"))
            .text(|| self.label.or(tooltip).unwrap_or_default())
            .tag(button)
    }
}
