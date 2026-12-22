//! The round buttons of the player bar and of what belongs to it.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, ClickEvent, ElementId, Hsla, IntoElement, Pixels, RenderOnce, SharedString,
    Transformation, Window, div, prelude::*, px, size, svg,
};
use gpui_base::Easing;

use crate::{
    ActiveTheme, Badge, BadgeTone, ComponentMeta, ComponentUse, DropdownMenu, FloatRegion,
    IconName, Menu, MenuTrigger, TipAnchor, component_meta, floating, focus, motion,
};

static BUTTON: ComponentMeta = component_meta!("BarButton");
static LIKE: ComponentMeta = component_meta!("LikeButton");
static QUALITY: ComponentMeta = component_meta!("QualityMark");

/// Does it, and says what it did.
type Act = Rc<dyn Fn(&mut Window, &mut App) -> Option<SharedString>>;
type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type MenuBuilder = Rc<dyn Fn(&mut Window, &mut App) -> Menu>;

/// Shows `text` while the pointer rests on `target`.
pub(crate) fn tipped<E: StatefulInteractiveElement + IntoElement + FluentBuilder>(
    id: ElementId,
    target: E,
    text: Option<SharedString>,
) -> (impl IntoElement + use<E>, Rc<Cell<Bounds<Pixels>>>) {
    let bounds = Rc::new(Cell::new(Bounds::default()));
    let at = bounds.clone();
    let target = target.when_some(text, |target, text| {
        target.on_hover(move |hovered, window, cx| {
            floating::hover_tip(&id, at.get(), &text, *hovered, window, cx);
        })
    });
    (floating::measured(target, bounds.clone()), bounds)
}

enum Face {
    Icon(IconName, Pixels),
    /// Some seconds back or on: an arrow around their number.
    Leap(bool, Pixels),
    Text(SharedString),
}

/// How long the arrow of a leap turns, how far, and how large its number is.
const TURN: Duration = Duration::from_millis(360);
const TURNED: f32 = 40. / 360.;
const SECONDS: f32 = 8.;

/// When a button that leaps was last pressed.
#[derive(Clone)]
pub struct Leap(Rc<Cell<Option<Instant>>>);

impl Leap {
    /// That of the button with this id. Only while drawing.
    pub fn of(id: &ElementId, window: &mut Window, cx: &mut App) -> Self {
        let pressed = window.use_keyed_state((id.clone(), "leap"), cx, |_, _| Self(Rc::default()));
        pressed.read(cx).clone()
    }

    /// The arrow turns now.
    pub fn press(&self, window: &mut Window) {
        self.0.set(Some(Instant::now()));
        window.refresh();
    }
}

/// Fifteen seconds back, or on: an arrow around the number, which turns a
/// little when its button is pressed.
#[derive(IntoElement)]
pub struct LeapIcon {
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

    /// Another colour while the pointer is over this group.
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

/// A round button on the player bar. Its icon becomes clearer under the
/// pointer, and takes the accent colour while what it stands for is on.
#[derive(IntoElement)]
pub struct BarButton {
    id: ElementId,
    face: Face,
    size: Pixels,
    color: Option<Hsla>,
    tooltip: Option<SharedString>,
    on: bool,
    held: bool,
    disabled: bool,
    act: Option<Act>,
    on_click: Option<ClickHandler>,
    usage: ComponentUse,
}

impl BarButton {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, icon: IconName) -> Self {
        Self::with_face(id, Face::Icon(icon, px(16.)))
    }

    /// With a word on it instead of an icon.
    #[track_caller]
    pub fn text(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        Self::with_face(id, Face::Text(text.into()))
    }

    /// Fifteen seconds back, or on. The arrow turns a little when it is
    /// pressed.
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
            tooltip: None,
            on: false,
            held: false,
            disabled: false,
            act: None,
            on_click: None,
            usage: ComponentUse::new(&BUTTON),
        }
    }

    /// One that changes the track: larger and as clear as text.
    #[track_caller]
    pub fn skip(id: impl Into<ElementId>, icon: IconName, cx: &App) -> Self {
        Self::with_face(id, Face::Icon(icon, px(17.))).color(cx.theme().text)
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

    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    /// What it stands for is on.
    pub fn on(mut self, on: bool) -> Self {
        self.on = on;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// What `act` returns shows above the button for a moment.
    pub fn act(
        mut self,
        act: impl Fn(&mut Window, &mut App) -> Option<SharedString> + 'static,
    ) -> Self {
        self.act = Some(Rc::new(act));
        self
    }
}

impl MenuTrigger for BarButton {
    fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }

    fn showing(mut self, showing: bool) -> Self {
        self.held = showing;
        self
    }
}

impl RenderOnce for BarButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let leap = match self.face {
            Face::Leap(..) => Some(Leap::of(&self.id, window, cx)),
            _ => None,
        };
        let focus = focus::focus_of(&self.id, window, cx);
        let ring = focus::focus_ring(&focus, self.size / 2., window, cx);
        let theme = cx.theme();
        let (hover, pressed, clear) = (theme.hover, theme.pressed, theme.text);
        let color = if self.on {
            theme.accent
        } else {
            self.color.unwrap_or(theme.text_on_glass)
        };
        let clear = if self.on { theme.accent_hover } else { clear };
        let group: SharedString = format!("{:?}", self.id).into();
        let live = !self.disabled;
        let face = match self.face {
            Face::Icon(icon, size) => svg()
                .path(icon.path())
                .flex_none()
                .size(size)
                .text_color(color)
                .when(live, |icon| {
                    icon.group_hover(group.clone(), move |style| style.text_color(clear))
                })
                .into_any_element(),
            Face::Leap(back, size) => {
                let leap = Leap::of(&self.id, window, cx);
                let icon = LeapIcon::new(back, &leap, size, color);
                if live {
                    icon.hovered(group.clone(), clear)
                } else {
                    icon
                }
                .into_any_element()
            }
            Face::Text(text) => div()
                .text_size(theme.text_small)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(color)
                .child(text)
                .into_any_element(),
        };
        let button = gpui_base::Button::new(self.id.clone())
            .group(group)
            .relative()
            .track_focus(&focus)
            .key_context(focus::PRESSED)
            .children(ring)
            .disabled(self.disabled)
            .flex_none()
            .size(self.size)
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .when(self.held, |button| button.bg(pressed))
            .when(self.disabled, |button| button.opacity(0.35))
            .when(live, |button| {
                button
                    .hover(move |style| style.bg(hover))
                    .active(move |style| style.bg(pressed))
            })
            .child(face);
        let text = self.tooltip.clone().filter(|_| !self.held && live);
        let id = self.id;
        let (act, on_click) = (self.act, self.on_click);
        let bounds = Rc::new(Cell::new(Bounds::default()));
        let (tip_id, tip_at) = (id.clone(), bounds.clone());
        let button = button
            .when_some(text, |button, text| {
                button.on_hover(move |hovered, window, cx| {
                    floating::hover_tip(&tip_id, tip_at.get(), &text, *hovered, window, cx);
                })
            })
            .when(live && (act.is_some() || on_click.is_some()), |button| {
                let at = bounds.clone();
                button.on_click(move |event, window, cx| {
                    if let Some(leap) = &leap {
                        leap.press(window);
                    }
                    if let Some(on_click) = &on_click {
                        on_click(event, window, cx);
                    }
                    if let Some(said) = act.as_ref().and_then(|act| act(window, cx)) {
                        floating::flash_tip(&id, at.get(), said, window, cx);
                    }
                })
            });
        self.usage
            .text(|| self.tooltip.unwrap_or_default())
            .tag(floating::measured(button, bounds))
    }
}

const POP: Duration = Duration::from_millis(320);

/// How large the heart is this far into its little jump.
fn pop(done: f32) -> f32 {
    let part = |from: f32, to: f32, at: f32| from + (to - from) * Easing::EaseOut.sample(at);
    if done < 0.5 {
        part(0.82, 1.16, done * 2.)
    } else {
        part(1.16, 1., done * 2. - 1.)
    }
}

/// Whether the user likes something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Liking {
    /// Nobody is signed in: it can only say so.
    Nobody,
    No,
    Yes,
}

/// The heart. It jumps when it is given.
#[derive(IntoElement)]
pub struct LikeButton {
    id: ElementId,
    /// What it is about. Another one's heart does not jump.
    about: u64,
    liking: Liking,
    size: Pixels,
    icon_size: Pixels,
    color: Option<Hsla>,
    anchor: Option<TipAnchor>,
    act: Act,
    usage: ComponentUse,
}

impl LikeButton {
    /// What `act` returns shows above the button for a moment. Without an
    /// account it is not called.
    #[track_caller]
    pub fn new(
        id: impl Into<ElementId>,
        about: u64,
        liking: Liking,
        act: impl Fn(&mut Window, &mut App) -> Option<SharedString> + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            about,
            liking,
            size: px(26.),
            icon_size: px(15.),
            color: None,
            anchor: None,
            act: Rc::new(act),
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

    /// Of an empty heart, instead of that of text on glass.
    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }
}

/// Why the heart cannot be given.
const NOBODY: &str = "登录后才能喜欢";

impl LikeButton {
    /// Where it is, for whoever says something about it from elsewhere.
    pub fn anchor(mut self, anchor: &TipAnchor) -> Self {
        self.anchor = Some(anchor.clone());
        self
    }
}

impl RenderOnce for LikeButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let seen = window.use_keyed_state((self.id.clone(), "seen"), cx, |_, _| {
            (self.about, self.liking, None::<Instant>)
        });
        let since = seen.update(cx, |seen, _| {
            if (seen.0, seen.1) != (self.about, self.liking) {
                let given = seen.0 == self.about && self.liking == Liking::Yes;
                *seen = (self.about, self.liking, given.then(Instant::now));
            }
            seen.2
        });
        let done = since.map_or(1., |since| {
            motion::since(since, POP, Easing::Linear, window, cx)
        });
        let focus = focus::focus_of(&self.id, window, cx);
        let ring = focus::focus_ring(&focus, self.size / 2., window, cx);
        let theme = cx.theme();
        let liked = self.liking == Liking::Yes;
        let (color, hover) = if liked {
            (theme.accent, theme.accent_hover)
        } else {
            (self.color.unwrap_or(theme.text_on_glass), theme.text)
        };
        let icon = if liked {
            IconName::HeartFilled
        } else {
            IconName::Heart
        };
        let nobody = self.liking == Liking::Nobody;
        let group: SharedString = format!("{:?}", self.id).into();
        let heart = svg()
            .path(icon.path())
            .flex_none()
            .size(self.icon_size)
            .text_color(color)
            .when(nobody, |heart| heart.opacity(0.4))
            .when(!nobody, |heart| {
                heart.group_hover(group.clone(), move |style| style.text_color(hover))
            })
            .when(done < 1., |heart| {
                let scale = pop(done);
                heart.with_transformation(Transformation::scale(size(scale, scale)))
            });
        let (hovered, pressed) = (theme.hover, theme.pressed);
        let act = self.act;
        let id = self.id.clone();
        let button = gpui_base::Button::new(self.id.clone())
            .group(group)
            .relative()
            .track_focus(&focus)
            .key_context(focus::PRESSED)
            .children(ring)
            .flex_none()
            .size(self.size)
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .when(!nobody, |button| {
                button
                    .hover(move |style| style.bg(hovered))
                    .active(move |style| style.bg(pressed))
            })
            .child(heart);
        let anchor = self.anchor.unwrap_or_default();
        let (tip_id, tip_at, at) = (id.clone(), anchor.clone(), anchor.clone());
        let text: SharedString = match self.liking {
            Liking::Nobody => NOBODY,
            Liking::No => "喜欢",
            Liking::Yes => "取消喜欢",
        }
        .into();
        let button = button
            .on_hover(move |hovered, window, cx| {
                floating::hover_tip(&tip_id, tip_at.bounds(), &text, *hovered, window, cx);
            })
            .on_click(move |_, window, cx| {
                let said = if nobody {
                    Some(NOBODY.into())
                } else {
                    act(window, cx)
                };
                if let Some(said) = said {
                    floating::flash_tip(&id, at.bounds(), said, window, cx);
                }
            });
        self.usage
            .props(|| format!("liked={liked}"))
            .tag(floating::measured(button, anchor.cell()))
    }
}

/// The mark for the quality of what plays, which opens the choice of one.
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

    /// The menu opens above this region instead of below the mark.
    pub fn over(mut self, region: &FloatRegion) -> Self {
        self.region = Some(region.clone());
        self
    }
}

#[derive(IntoElement)]
struct QualityButton {
    label: SharedString,
    golden: bool,
    held: bool,
    on_click: Option<ClickHandler>,
}

impl MenuTrigger for QualityButton {
    fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }

    fn showing(mut self, showing: bool) -> Self {
        self.held = showing;
        self
    }
}

impl RenderOnce for QualityButton {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (tone, ink) = if self.golden {
            (BadgeTone::Gold, theme.gold)
        } else {
            (BadgeTone::Neutral, theme.text_secondary)
        };
        let hover = ink.opacity(0.1);
        let mark = div()
            .id("quality")
            .flex_none()
            .rounded(theme.radius_xs)
            .cursor_pointer()
            .when(self.held, |mark| mark.bg(hover))
            .hover(move |style| style.bg(hover))
            .when_some(self.on_click, |mark, on_click| {
                mark.on_click(move |event, window, cx| on_click(event, window, cx))
            })
            .child(Badge::new(self.label).tone(tone));
        let text = (!self.held).then(|| "音质".into());
        tipped("quality-tip".into(), mark, text).0
    }
}

impl RenderOnce for QualityMark {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let menu = self.menu;
        let label = self.label.clone();
        let trigger = QualityButton {
            label: self.label,
            golden: self.golden,
            held: false,
            on_click: None,
        };
        let opened = DropdownMenu::new("quality-menu", trigger, move |window, cx| menu(window, cx));
        let opened = match &self.region {
            Some(region) => opened.over(region),
            None => opened,
        };
        self.usage.text(|| label).tag(opened)
    }
}
