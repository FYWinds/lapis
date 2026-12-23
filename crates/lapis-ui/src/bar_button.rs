//! Round buttons for the player bar and related controls.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    App, ClickEvent, ElementId, Hsla, IntoElement, Pixels, RenderOnce, SharedString,
    Transformation, Window, div, point, prelude::*, px, size, svg,
};
use gpui_base::spring;

use crate::press::{Manner, Under, manner};
use crate::text::parts as text;
use crate::{
    ActiveTheme, Badge, BadgeTone, ComponentMeta, ComponentUse, DropdownMenu, FloatRegion,
    IconName, Menu, MenuTrigger, component_meta, motion,
};

static BUTTON: ComponentMeta = component_meta!("BarButton");
static LIKE: ComponentMeta = component_meta!("LikeButton");
static QUALITY: ComponentMeta = component_meta!("QualityMark");

type MenuBuilder = Rc<dyn Fn(&mut Window, &mut App) -> Menu>;

enum Face {
    Icon(IconName, Pixels),
    /// Skip back (`true`) or forward: a circular arrow around the seconds.
    Leap(bool, Pixels),
    Text(SharedString),
}

/// Duration and angle of the skip arrow's turn, and the font size of its number.
const TURN: Duration = Duration::from_millis(360);
const TURNED: f32 = 40. / 360.;
const SECONDS: f32 = 8.;

/// When a skip button was last pressed.
#[derive(Clone)]
struct Leap(Rc<Cell<Option<Instant>>>);

impl Leap {
    /// Returns the state of the button with this id. Call only while drawing.
    fn of(id: &ElementId, window: &mut Window, cx: &mut App) -> Self {
        let pressed = window.use_keyed_state((id.clone(), "leap"), cx, |_, _| Self(Rc::default()));
        pressed.read(cx).clone()
    }

    /// Starts the arrow's turn.
    fn press(&self, window: &mut Window) {
        self.0.set(Some(Instant::now()));
        window.refresh();
    }
}

/// The icon for skipping 15 seconds back or forward: a circular arrow around
/// the number, which turns slightly when the button is pressed.
#[derive(IntoElement)]
struct LeapIcon {
    back: bool,
    leap: Leap,
    size: Pixels,
    color: Hsla,
    hovered: Option<(SharedString, Hsla)>,
}

impl LeapIcon {
    pub fn new(back: bool, leap: &Leap, size: Pixels, color: Hsla) -> Self {
        Self {
            back,
            leap: leap.clone(),
            size,
            color,
            hovered: None,
        }
    }

    /// Uses another color while the pointer is over `group`.
    pub fn hovered(mut self, group: SharedString, color: Hsla) -> Self {
        self.hovered = Some((group, color));
        self
    }
}

impl RenderOnce for LeapIcon {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let turn = self.leap.0.get().map_or(0., |since| {
            let done = motion::since(since, TURN, motion::EMPHASIZED_OUT, window, cx);
            TURNED * (1. - (2. * done - 1.).abs())
        });
        let (icon, turn) = if self.back {
            (IconName::RotateCcw, -turn)
        } else {
            (IconName::RotateCw, turn)
        };
        let hovered = self.hovered;
        let arrow = svg()
            .path(icon.path())
            .size(self.size)
            .text_color(self.color)
            .when(turn != 0., |arrow| {
                let angle = gpui::radians(turn * std::f32::consts::TAU);
                arrow.with_transformation(Transformation::rotate(angle))
            });
        let number = div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(SECONDS))
            .line_height(px(SECONDS))
            .font_weight(gpui::FontWeight::BOLD)
            .text_color(self.color)
            .child("15");
        let (arrow, number) = match hovered {
            Some((group, color)) => (
                arrow.group_hover(group.clone(), move |style| style.text_color(color)),
                number.group_hover(group, move |style| style.text_color(color)),
            ),
            None => (arrow, number),
        };
        div()
            .relative()
            .flex_none()
            .size(self.size)
            .child(arrow)
            .child(number)
    }
}

/// Hover group that lets the icon react to the pointer being over its button.
const GROUP: &str = "lapis-bar-button";

/// A round button on the player bar. Its icon gets more contrast on hover and
/// uses the accent color while the button is on.
#[derive(IntoElement)]
pub struct BarButton {
    id: ElementId,
    face: Face,
    size: Pixels,
    color: Option<Hsla>,
    on: bool,
    manner: Manner,
    usage: ComponentUse,
}

impl BarButton {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, icon: IconName) -> Self {
        Self::with_face(id, Face::Icon(icon, px(16.)))
    }

    /// Shows text instead of an icon.
    #[track_caller]
    pub fn text(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        Self::with_face(id, Face::Text(text.into()))
    }

    /// Skips 15 seconds back or forward. The arrow turns slightly on press.
    #[track_caller]
    pub fn leap(id: impl Into<ElementId>, back: bool) -> Self {
        Self::with_face(id, Face::Leap(back, px(21.)))
    }

    #[track_caller]
    fn with_face(id: impl Into<ElementId>, face: Face) -> Self {
        Self {
            id: id.into(),
            face,
            size: px(32.),
            color: None,
            on: false,
            manner: Manner::default(),
            usage: ComponentUse::new(&BUTTON),
        }
    }

    pub fn size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }

    pub fn icon_size(mut self, size: Pixels) -> Self {
        if let Face::Icon(_, own) | Face::Leap(_, own) = &mut self.face {
            *own = size;
        }
        self
    }

    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    pub fn on(mut self, on: bool) -> Self {
        self.on = on;
        self
    }

    /// Runs `act` on click and briefly shows the text it returns above the
    /// button.
    pub fn act(
        mut self,
        act: impl Fn(&mut Window, &mut App) -> Option<SharedString> + 'static,
    ) -> Self {
        self.manner.act = Some(Rc::new(act));
        self
    }

    manner!();
}

impl RenderOnce for BarButton {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let live = self.manner.is_live();
        let theme = cx.theme();
        let (hover, pressed, small) = (theme.hover, theme.pressed, theme.text_small);
        let (color, clear) = if self.on {
            (theme.accent, theme.accent_hover)
        } else {
            (self.color.unwrap_or(theme.text_on_glass), theme.text)
        };
        let face = match self.face {
            Face::Icon(
                icon @ (IconName::VolumeX | IconName::Volume1 | IconName::Volume2),
                size,
            ) => {
                // The volume icons are centered individually, so the speaker
                // would jump when the number of waves changes. Animate it.
                let way = window.pixel_snap(icon.centering(size).x);
                let id = (self.id.clone(), "centering");
                let way = spring(id, way, motion::quick(), window, cx);
                svg()
                    .path(icon.path())
                    .flex_none()
                    .size(size)
                    .text_color(color)
                    .when(live, |icon| {
                        icon.group_hover(GROUP, move |style| style.text_color(clear))
                    })
                    .with_transformation(Transformation::translate(point(way, px(0.))))
                    .into_any_element()
            }
            Face::Icon(icon, size) => icon
                .drawing(size)
                .text_color(color)
                .when(live, |icon| {
                    icon.group_hover(GROUP, move |style| style.text_color(clear))
                })
                .into_any_element(),
            Face::Leap(back, size) => {
                let leap = Leap::of(&self.id, window, cx);
                let icon = LeapIcon::new(back, &leap, size, color);
                let on_click = self.manner.on_click.take();
                self.manner.on_click = Some(Rc::new(move |event, window, cx| {
                    leap.press(window);
                    if let Some(on_click) = &on_click {
                        on_click(event, window, cx);
                    }
                }));
                if live {
                    icon.hovered(GROUP.into(), clear)
                } else {
                    icon
                }
                .into_any_element()
            }
            Face::Text(text) => div()
                .text_size(small)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(color)
                .child(text)
                .into_any_element(),
        };
        let tooltip = self.manner.tooltip.clone();
        let button = gpui_base::Button::new(self.id.clone())
            .group(GROUP)
            .flex_none()
            .size(self.size)
            .rounded_full()
            .when(self.manner.held, |button| button.bg(pressed))
            .styles(|styles| styles.disabled(|style| style.opacity(0.35)))
            .when_some(tooltip.clone(), gpui_base::Button::accessibility_label)
            .child(face);
        let (under, radius) = (Under::new(hover, pressed), self.size / 2.);
        let button = self
            .manner
            .apply(&self.id, button, Some(under), radius, window, cx);
        self.usage.text(|| tooltip.unwrap_or_default()).tag(button)
    }
}

/// The like button. Its heart bounces when it changes to liked.
#[derive(IntoElement)]
pub struct LikeButton {
    id: ElementId,
    /// The id of the liked item. Switching items does not animate the heart.
    about: u64,
    liked: bool,
    size: Pixels,
    icon_size: Pixels,
    color: Option<Hsla>,
    manner: Manner,
    usage: ComponentUse,
}

impl LikeButton {
    /// The text `act` returns is briefly shown above the button.
    #[track_caller]
    pub fn new(
        id: impl Into<ElementId>,
        about: u64,
        liked: bool,
        act: impl Fn(&mut Window, &mut App) -> Option<SharedString> + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            about,
            liked,
            size: px(26.),
            icon_size: px(15.),
            color: None,
            manner: Manner {
                tooltip: Some(if liked { text::unlike() } else { text::like() }.into()),
                act: Some(Rc::new(act)),
                ..Manner::default()
            },
            usage: ComponentUse::new(&LIKE),
        }
    }

    pub fn size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }

    pub fn icon_size(mut self, size: Pixels) -> Self {
        self.icon_size = size;
        self
    }

    /// Color of the empty heart. The default is the text color on glass.
    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    manner!();
}

impl RenderOnce for LikeButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (about, liked) = (self.about, self.liked);
        let seen = window.use_keyed_state((self.id.clone(), "seen"), cx, |_, _| {
            (about, liked, None::<Instant>)
        });
        let since = seen.update(cx, |seen, _| {
            if (seen.0, seen.1) != (about, liked) {
                let given = seen.0 == about && liked;
                *seen = (about, liked, given.then(Instant::now));
            }
            seen.2
        });
        let scale = since.map_or(1., |since| motion::pop(since, window, cx));
        let theme = cx.theme();
        let (icon, color, clear) = if liked {
            (IconName::HeartFilled, theme.accent, theme.accent_hover)
        } else {
            let color = self.color.unwrap_or(theme.text_on_glass);
            (IconName::Heart, color, theme.text)
        };
        let heart = icon
            .drawing(self.icon_size)
            .text_color(color)
            .when(self.manner.is_live(), |heart| {
                heart.group_hover(GROUP, move |style| style.text_color(clear))
            })
            .when(scale != 1., |heart| {
                heart.with_transformation(Transformation::scale(size(scale, scale)))
            });
        let button = gpui_base::Button::new(self.id.clone())
            .group(GROUP)
            .flex_none()
            .size(self.size)
            .rounded_full()
            .when_some(
                self.manner.tooltip.clone(),
                gpui_base::Button::accessibility_label,
            )
            .child(heart);
        let (under, radius) = (Under::new(theme.hover, theme.pressed), self.size / 2.);
        let button = self
            .manner
            .apply(&self.id, button, Some(under), radius, window, cx);
        self.usage.props(|| format!("liked={liked}")).tag(button)
    }
}

/// Shows the quality of the current track and opens the quality menu.
#[derive(IntoElement)]
pub struct QualityMark {
    label: SharedString,
    golden: bool,
    menu: MenuBuilder,
    region: Option<FloatRegion>,
    usage: ComponentUse,
}

impl QualityMark {
    #[track_caller]
    pub fn new(
        label: impl Into<SharedString>,
        golden: bool,
        menu: impl Fn(&mut Window, &mut App) -> Menu + 'static,
    ) -> Self {
        Self {
            label: label.into(),
            golden,
            menu: Rc::new(menu),
            region: None,
            usage: ComponentUse::new(&QUALITY),
        }
    }

    /// Opens the menu above this region instead of below the mark.
    pub fn over(mut self, region: &FloatRegion) -> Self {
        self.region = Some(region.clone());
        self
    }
}

#[derive(IntoElement)]
struct QualityButton {
    label: SharedString,
    golden: bool,
    manner: Manner,
}

impl MenuTrigger for QualityButton {
    fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.manner.on_click = Some(Rc::new(handler));
        self
    }

    fn showing(mut self, showing: bool) -> Self {
        self.manner.held = showing;
        self
    }
}

impl RenderOnce for QualityButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (tone, ink) = if self.golden {
            (BadgeTone::Gold, theme.gold)
        } else {
            (BadgeTone::Neutral, theme.text_secondary)
        };
        let (hover, radius) = (ink.opacity(0.1), theme.radius_xs);
        let mark = gpui_base::Button::new("quality")
            .flex_none()
            .rounded(radius)
            .when(self.manner.held, |mark| mark.bg(hover))
            .child(Badge::new(self.label).tone(tone));
        let under = Under::new(hover, hover).pointing();
        self.manner
            .apply(&"quality".into(), mark, Some(under), radius, window, cx)
    }
}

impl RenderOnce for QualityMark {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let menu = self.menu;
        let label = self.label.clone();
        let trigger = QualityButton {
            label: self.label,
            golden: self.golden,
            manner: Manner {
                tooltip: Some(text::quality().into()),
                ..Manner::default()
            },
        };
        let opened = DropdownMenu::new("quality-menu", trigger, move |window, cx| menu(window, cx));
        let opened = match &self.region {
            Some(region) => opened.over(region),
            None => opened,
        };
        self.usage.text(|| label).tag(opened)
    }
}
