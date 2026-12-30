use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, Bounds, Div, ElementId, Entity, FontWeight, Hsla, IntoElement, MouseDownEvent,
    Pixels, RenderOnce, ScrollDelta, ScrollEvent, SharedString, Task, Window, black, canvas, div,
    prelude::*, px, white,
};
use gpui_base::slider::SliderState;
use gpui_base::transition;

use crate::Spinner;
use crate::field::HoldHandler;
use crate::press::{Manner, Under};
use crate::rim::ProgressRim;
use crate::scrub::{Dragged, Grip, Naming, SeekHandler};
use crate::seek_bar::{Progress, SeekBar, SeekLine};
use crate::swap::{CoverSwap, swap};
use crate::text::{parts, player_bar as text};
use crate::{
    ActiveTheme, BarButton, ComponentMeta, ComponentUse, ContextMenu, CoverArt, FloatRegion, Glass,
    Icon, IconName, ItemBuilder, LinkText, Menu, MorphIcon, MorphStyle, Popover, Slider, Wording,
    component_meta, floating, format, motion, tipped,
};

static META: ComponentMeta = component_meta!("PlayerBar");
static MODE: ComponentMeta = component_meta!("ModeButton");
static VOLUME: ComponentMeta = component_meta!("VolumeButton");

type Act = Rc<dyn Fn(&mut Window, &mut App)>;
type MenuBuilder = Rc<dyn Fn(&mut Window, &mut App) -> Menu>;
type SwitchHandler = Rc<dyn Fn(&mut Window, &mut App) -> SharedString>;
type MuteHandler = Rc<dyn Fn(bool, &mut Window, &mut App)>;

/// How long a track may load before the bar shows that it is loading.
const PATIENCE: Duration = Duration::from_millis(300);

/// The bar along the bottom of the window: the current track, the transport
/// controls, and the playback progress along its rim.
///
/// It fills its parent. Menus and popovers of its buttons float above the whole
/// bar: pass them the [`FloatRegion`] the bar was created with.
#[derive(IntoElement)]
pub struct PlayerBar {
    id: ElementId,
    region: FloatRegion,
    playing: bool,
    now: Option<NowPlaying>,
    panel_open: bool,
    mode: Option<AnyElement>,
    back: Option<AnyElement>,
    forward: Option<AnyElement>,
    volume: Option<AnyElement>,
    tools: Vec<AnyElement>,
    on_play_pause: Option<Act>,
    on_seek: Option<SeekHandler>,
    naming: Option<Naming>,
    usage: ComponentUse,
}

/// State of a track that is supposed to play.
#[derive(Clone, Default)]
pub enum BarState {
    #[default]
    Sounding,
    /// No sound yet.
    Loading,
    Failed(Trouble),
}

/// Why a track does not play, and a handler to try again.
#[derive(Clone)]
pub struct Trouble {
    pub icon: IconName,
    pub text: SharedString,
    pub retry: Act,
}

/// Something about the playback that is not an error, and what can be done about
/// it.
#[derive(Clone)]
pub struct Remark {
    pub icon: IconName,
    pub text: SharedString,
    pub action: SharedString,
    pub tooltip: SharedString,
    pub act: Act,
}

/// A name with an optional link.
#[derive(Clone)]
pub struct Link {
    pub name: Wording,
    pub open: Option<Act>,
    offers: Option<ItemBuilder>,
}

impl Link {
    /// A name without a link.
    pub fn plain(name: impl Into<Wording>) -> Self {
        Self {
            name: name.into(),
            open: None,
            offers: None,
        }
    }

    pub fn new(name: impl Into<Wording>, open: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self {
            name: name.into(),
            open: Some(Rc::new(open)),
            offers: None,
        }
    }

    /// Adds `item` to the context menu when the name is pressed. See
    /// [`offering`](crate::offering).
    pub fn offering(mut self, item: ItemBuilder) -> Self {
        self.offers = Some(item);
        self
    }
}

impl PartialEq for Link {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name && self.open.is_some() == other.open.is_some()
    }
}

/// Several names in one line, each with a link of its own. All use the script
/// of the first.
#[derive(IntoElement)]
pub struct Links {
    id: ElementId,
    links: Rc<[Link]>,
}

impl Links {
    pub fn new(id: impl Into<ElementId>, links: Rc<[Link]>) -> Self {
        Self {
            id: id.into(),
            links,
        }
    }
}

impl RenderOnce for Links {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let script = self.links.first().map(|link| link.name.script());
        let mut line = LinkText::new(self.id).script(script.unwrap_or_default());
        for (index, link) in self.links.iter().enumerate() {
            if index > 0 {
                line = line.text(" / ");
            }
            line = match link.open.clone() {
                Some(open) => {
                    line.link(link.name.text().clone(), move |window, cx| open(window, cx))
                }
                None => line.text(link.name.text().clone()),
            };
            if let Some(item) = link.offers.clone() {
                line = line.offering(item);
            }
        }
        line
    }
}

/// What the player bar shows about the current track.
pub struct NowPlaying {
    pub cover: CoverArt,
    pub title: Link,
    pub artists: Rc<[Link]>,
    pub progress: Progress,
    pub state: BarState,
    /// Shown instead of the artists.
    pub remark: Option<Remark>,
    /// Shown after the title: a [`QualityMark`](crate::QualityMark) and a
    /// [`LikeButton`](crate::LikeButton).
    pub marks: Vec<AnyElement>,
    /// Runs when the cover is clicked.
    pub open: Act,
    /// Opened by a right click on the cover or the text.
    pub menu: MenuBuilder,
    /// Tracks the position of the cover, for animations that start there. The
    /// cover is not drawn while `is_away` is set.
    pub place: FloatRegion,
    pub is_away: bool,
}

impl PlayerBar {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, region: &FloatRegion) -> Self {
        Self {
            id: id.into(),
            region: region.clone(),
            playing: false,
            now: None,
            panel_open: false,
            mode: None,
            back: None,
            forward: None,
            volume: None,
            tools: Vec::new(),
            on_play_pause: None,
            on_seek: None,
            naming: None,
            usage: ComponentUse::new(&META),
        }
    }

    /// `None` shows the bar of an empty queue.
    pub fn now(mut self, now: Option<NowPlaying>) -> Self {
        self.now = now;
        self
    }

    pub fn playing(mut self, playing: bool) -> Self {
        self.playing = playing;
        self
    }

    /// While a panel shows the current track, the bar has a plain progress bar
    /// in its place.
    pub fn panel_open(mut self, open: bool) -> Self {
        self.panel_open = open;
        self
    }

    /// Returns the name of a position in the track, for the tooltip that shows
    /// its time.
    pub fn naming(mut self, naming: impl Fn(Duration) -> Option<SharedString> + 'static) -> Self {
        self.naming = Some(Rc::new(naming));
        self
    }

    /// The control left of the transport buttons: a [`ModeButton`].
    pub fn mode(mut self, mode: impl IntoElement) -> Self {
        self.mode = Some(mode.into_any_element());
        self
    }

    /// The button left of the play button.
    pub fn back(mut self, back: impl IntoElement) -> Self {
        self.back = Some(back.into_any_element());
        self
    }

    /// The button right of the play button.
    pub fn forward(mut self, forward: impl IntoElement) -> Self {
        self.forward = Some(forward.into_any_element());
        self
    }

    /// The control right of the transport buttons: a [`VolumeButton`].
    pub fn volume(mut self, volume: impl IntoElement) -> Self {
        self.volume = Some(volume.into_any_element());
        self
    }

    /// Adds a control after the playback times.
    pub fn tool(mut self, tool: impl IntoElement) -> Self {
        self.tools.push(tool.into_any_element());
        self
    }

    pub fn on_play_pause(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_play_pause = Some(Rc::new(handler));
        self
    }

    /// Called with a position from 0 to 1 when the user releases the progress
    /// bar.
    pub fn on_seek(mut self, handler: impl Fn(f32, &mut Window, &mut App) + 'static) -> Self {
        self.on_seek = Some(Rc::new(handler));
        self
    }
}

/// Appearance of the large play button.
struct Disc {
    size: f32,
    icon: f32,
    ink: Hsla,
    /// Backgrounds at rest, under the pointer and pressed.
    grounds: [Hsla; 3],
    /// Ring around the button while the pointer is over it.
    halo: Option<Hsla>,
}

impl Disc {
    fn of_bar(is_there: bool, cx: &App) -> Self {
        let theme = cx.theme();
        let (ink, ground) = if is_there {
            (theme.on_accent, theme.accent)
        } else {
            (theme.text, theme.ink(0.1))
        };
        Self {
            size: 40.,
            icon: 17.,
            ink,
            grounds: [ground, theme.accent_hover, theme.accent_pressed],
            halo: None,
        }
    }
}

/// The large play button. `playing` is `None` if there is nothing to play.
fn play_button(
    look: Disc,
    playing: Option<bool>,
    state: &BarState,
    act: Option<Act>,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let is_loading = matches!(state, BarState::Loading) && playing == Some(true);
    let waits = takes_long(is_loading, window, cx);
    let Disc { ink, icon, .. } = look;
    let [ground, hover, pressed] = look.grounds;
    let id = ElementId::from("play-pause");
    let button = gpui_base::Button::new(id.clone())
        .flex_none()
        .size(px(look.size))
        .rounded_full()
        .bg(ground)
        .group("play-pause")
        .styles(|styles| styles.disabled(|style| style.opacity(0.35)))
        .children(look.halo.map(|halo| {
            div()
                .absolute()
                .inset(px(-5.))
                .rounded_full()
                .border(px(5.))
                .border_color(halo)
                .invisible()
                .group_hover("play-pause", |style| style.visible())
        }))
        .child(if waits {
            Spinner::new(px(icon + 1.), ink).into_any_element()
        } else if playing == Some(true) {
            Icon::new(IconName::PauseFilled)
                .size(px(icon))
                .color(ink)
                .into_any_element()
        } else {
            div()
                .ml(px(2.))
                .child(Icon::new(IconName::PlayFilled).size(px(icon)).color(ink))
                .into_any_element()
        });
    let tip = match (state, playing) {
        (BarState::Failed(_), _) => text::try_again(),
        _ if waits => text::loading(),
        (_, Some(true)) => parts::pause(),
        _ => parts::play(),
    };
    let manner = Manner {
        tooltip: Some(tip.into()),
        disabled: playing.is_none(),
        on_click: act
            .map(|act| Rc::new(move |_: &_, window: &mut _, cx: &mut _| act(window, cx)) as _),
        ..Manner::default()
    };
    let button = button.accessibility_label(tip);
    let under = Under::new(hover, pressed);
    manner.apply(&id, button, Some(under), px(look.size / 2.), window, cx)
}

/// Whether loading has taken longer than [`PATIENCE`].
fn takes_long(is_loading: bool, window: &mut Window, cx: &mut App) -> bool {
    let wait = window.use_keyed_state("loading", cx, |_, _| None::<Wait>);
    if is_loading == wait.read(cx).is_some() {
        return wait.read(cx).as_ref().is_some_and(|wait| wait.is_over);
    }
    wait.update(cx, |state, cx| {
        *state = is_loading.then(|| Wait {
            is_over: false,
            _ends: cx.spawn(async move |wait, cx| {
                cx.background_executor().timer(PATIENCE).await;
                let _ = wait.update(cx, |wait, cx| {
                    if let Some(wait) = wait {
                        wait.is_over = true;
                        cx.notify();
                    }
                });
            }),
        });
    });
    false
}

struct Wait {
    is_over: bool,
    /// Dropped, and thereby canceled, when loading ends.
    _ends: Task<()>,
}

/// The play/pause button as a disc in the text color, for places where the
/// background has colors of its own.
#[derive(IntoElement)]
pub struct PlayDisc {
    look: Disc,
    playing: Option<bool>,
    state: BarState,
    act: Act,
}

impl PlayDisc {
    /// `ink` is the color of the icon and should match the background.
    /// `playing` is `None` if there is nothing to play.
    pub fn new(
        size: Pixels,
        ink: Hsla,
        playing: Option<bool>,
        state: BarState,
        act: impl Fn(&mut Window, &mut App) + 'static,
        cx: &App,
    ) -> Self {
        let theme = cx.theme();
        let size = size.as_f32();
        Self {
            look: Disc {
                size,
                icon: (size * 0.42).round(),
                ink,
                grounds: [theme.text, theme.text, theme.ink(0.78)],
                halo: Some(theme.ink(0.12)),
            },
            playing,
            state,
            act: Rc::new(act),
        }
    }

    pub fn icon_size(mut self, size: Pixels) -> Self {
        self.look.icon = size.as_f32();
        self
    }
}

impl RenderOnce for PlayDisc {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        play_button(
            self.look,
            self.playing,
            &self.state,
            Some(self.act),
            window,
            cx,
        )
    }
}

/// The reason a track does not play, with a button to try again.
#[derive(IntoElement)]
pub struct TroubleLine(pub Trouble);

impl RenderOnce for TroubleLine {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Trouble { icon, text, retry } = self.0;
        let (ink, danger) = (cx.theme().text, cx.theme().danger);
        let again = Manner::of(move |_, window, cx| retry(window, cx));
        let again = text_action("retry", text::retry().into(), again, window, cx);
        status(Icon::new(icon).color(danger), text, again).text_color(ink)
    }
}

/// A [`Remark`] in one line, in the color of the surrounding text.
#[derive(IntoElement)]
pub struct RemarkLine(pub Remark);

impl RenderOnce for RemarkLine {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Remark {
            icon,
            text,
            action,
            tooltip,
            act,
        } = self.0;
        let manner = Manner {
            tooltip: Some(tooltip),
            ..Manner::of(move |_, window, cx| act(window, cx))
        };
        let action = text_action("remark-action", action, manner, window, cx);
        status(Icon::new(icon), text, action)
    }
}

fn status(icon: Icon, text: SharedString, action: impl IntoElement) -> Div {
    div()
        .flex()
        .min_w_0()
        .items_center()
        .gap(px(5.))
        .child(icon.size(px(13.)))
        .child(div().min_w_0().truncate().child(text))
        .child(div().flex_none().ml(px(3.)).child(action))
}

/// A button that is only a word, for the end of a line.
fn text_action(
    id: &'static str,
    label: SharedString,
    manner: Manner,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let (accent, hover, radius) = (theme.accent, theme.accent_hover, theme.radius_xs);
    let id = ElementId::from(id);
    let button = gpui_base::Button::new(id.clone())
        .flex_none()
        .cursor_pointer()
        .line_height(window.line_height())
        .font_weight(FontWeight::MEDIUM)
        .text_color(accent)
        .hover(move |style| style.text_color(hover).underline())
        .child(label);
    manner.apply(&id, button, None, radius, window, cx)
}

/// The cover, the title and the artists.
fn about(now: NowPlaying, window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
    let words = swap("now-words", &(now.title, now.artists), window, cx);
    let theme = cx.theme();
    let secondary = theme.text_on_glass;
    let radius = theme.radius_lg;
    let (title, artists) = words.value;
    let open = now.open;
    let cover = div()
        .id("open-player")
        .group("now-cover")
        .relative()
        .flex_none()
        .size(px(48.))
        .cursor_pointer()
        .on_click(move |_, window, cx| open(window, cx))
        .child(now.place.measure())
        .child(CoverSwap::new("now-cover", now.cover, px(48.), radius))
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(radius)
                .bg(black().opacity(0.45))
                .flex()
                .items_center()
                .justify_center()
                .opacity(0.)
                .group_hover("now-cover", |style| style.opacity(1.))
                .child(Icon::new(IconName::ChevronUp).size(px(20.)).color(white())),
        );
    let cover = div()
        .flex_none()
        .when(now.is_away, |cover| cover.invisible())
        .child(tipped("open-player-tip", text::open_player(), cover));
    let second = match (now.state, now.remark) {
        (BarState::Failed(trouble), _) => TroubleLine(trouble).into_any_element(),
        (_, Some(remark)) => RemarkLine(remark).into_any_element(),
        (_, None) => Links::new("artists", artists).into_any_element(),
    };
    div()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(12.))
        .child(cover)
        .child(
            div()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(1.))
                .relative()
                .top(words.below)
                .opacity(words.opacity)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .id("title")
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .when_some(title.open, |name, open| {
                                    name.cursor_pointer()
                                        .on_click(move |_, window, cx| open(window, cx))
                                })
                                .child(title.name),
                        )
                        .children(now.marks),
                )
                .child(
                    div()
                        .min_w_0()
                        .text_size(theme.text_small)
                        .text_color(secondary)
                        .child(second),
                ),
        )
}

/// The progress bar that replaces [`about`] while a panel shows the track.
fn seeker(
    progress: Progress,
    dragged: &Dragged,
    naming: Option<Naming>,
    on_seek: SeekHandler,
) -> impl IntoElement + use<> {
    let bar = SeekBar::new("seek", progress, move |to, window, cx| {
        on_seek(to, window, cx);
    })
    .dragged(dragged.clone());
    let bar = match naming {
        Some(naming) => bar.naming(move |at| naming(at)),
        None => bar,
    };
    div()
        .size_full()
        .pl(px(12.))
        .flex()
        .items_center()
        .child(SeekLine::new(bar).widest(px(360.)))
}

impl RenderOnce for PlayerBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // Everything but the play button appears and disappears together.
        let there = transition(
            (self.id.clone(), "there"),
            if self.now.is_some() { 1. } else { 0. },
            motion::enter(),
            window,
            cx,
        );
        let beside = transition(
            (self.id.clone(), "beside"),
            if self.panel_open { 1. } else { 0. },
            motion::fade(),
            window,
            cx,
        );
        let grip = window
            .use_keyed_state((self.id.clone(), "grip"), cx, |_, _| Grip::default())
            .read(cx)
            .clone();
        let state = (self.now.as_ref()).map_or(BarState::Loading, |now| now.state.clone());
        let is_sounding = matches!(state, BarState::Sounding);
        let title = (self.now.as_ref()).map(|now| now.title.name.text().clone());
        let progress = self.now.as_ref().map(|now| now.progress);

        let play = play_button(
            Disc::of_bar(self.now.is_some(), cx),
            self.now.as_ref().map(|_| self.playing),
            &state,
            self.on_play_pause,
            window,
            cx,
        );
        let left = self.now.map(|now| {
            let (on_seek, naming) = (self.on_seek.clone(), self.naming.clone());
            let seeker = on_seek
                .filter(|_| beside > 0.)
                .map(|on_seek| seeker(now.progress, &grip.dragged, naming, on_seek));
            let menu = now.menu.clone();
            let about = (beside < 1.).then(|| {
                let about = about(now, window, cx);
                ContextMenu::new("now-menu", about, move |window, cx| menu(window, cx))
            });
            div()
                .relative()
                .size_full()
                .opacity(there)
                .children(about.map(|about| {
                    div()
                        .absolute()
                        .inset_0()
                        .top(px(6. * beside))
                        .flex()
                        .items_center()
                        .opacity(1. - beside)
                        .child(about)
                }))
                .children(seeker.map(|seeker| {
                    div()
                        .absolute()
                        .inset_0()
                        .top(px(6. * (1. - beside)))
                        .opacity(beside)
                        .child(seeker)
                }))
        });

        let theme = cx.theme();
        let radius = theme.radius_bar;
        let is_there = progress.is_some();
        let transport = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.))
            .when(is_there, |transport| {
                transport.children(self.mode).children(self.back)
            })
            .child(play)
            .when(is_there, |transport| {
                transport.children(self.forward).children(self.volume)
            });

        let times = progress.map(|progress| {
            let at = grip
                .dragged
                .get()
                .map_or(progress.at, |fraction| progress.length.mul_f32(fraction));
            div()
                .flex_none()
                .mr(px(8.))
                .opacity(1. - beside)
                .text_size(theme.text_small)
                .text_color(theme.text_on_glass)
                .font_features(format::tabular())
                .whitespace_nowrap()
                .child(format!(
                    "{} / {}",
                    format::clock(at),
                    format::clock(progress.length)
                ))
        });
        let tools = is_there.then(|| {
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap(px(2.))
                .opacity(there)
                .children(times.filter(|_| beside < 1.))
                .children(self.tools)
        });

        // The rim is lit by the sound, so it is hidden while there is none.
        let lit = there * (1. - beside);
        let rim = progress
            .zip(self.on_seek)
            .filter(|_| is_sounding && lit > 0.)
            .map(|(progress, on_seek)| {
                ProgressRim::new("progress", progress, grip, radius, move |to, window, cx| {
                    on_seek(to, window, cx)
                })
                .naming(self.naming)
            });
        let trail = (rim.as_ref()).map(|rim| rim.light(self.playing, lit, window, cx));
        let theme = cx.theme();

        let bar = div()
            .id(self.id)
            .relative()
            .size_full()
            .pl(px(8.))
            .pr(px(14.))
            .flex()
            .items_center()
            .gap(px(16.))
            .occlude()
            .font(theme.font())
            .text_size(theme.text_body)
            .text_color(theme.text)
            .child(Glass::large(radius).lit(trail).pane(cx))
            .child(self.region.measure())
            // The outer two share the space beside the transport controls,
            // which keeps those in the middle.
            .child(div().relative().flex_1().h_full().min_w_0().children(left))
            .child(div().relative().child(transport))
            .child(div().relative().flex_1().min_w_0().children(tools))
            // Last, so it is above the controls where its hit area overlaps.
            .children(rim);

        let playing = self.playing;
        self.usage
            .props(|| format!("playing={playing}"))
            .text(|| title.unwrap_or_default())
            .tag(bar)
    }
}

/// The button that cycles through the play modes. Its icon animates into the
/// next one, a click shows the name of the new mode, and a right click lists
/// all modes.
#[derive(IntoElement)]
pub struct ModeButton {
    id: ElementId,
    icon: IconName,
    name: SharedString,
    on: bool,
    size: Pixels,
    icon_size: Pixels,
    color: Option<Hsla>,
    style: MorphStyle,
    region: Option<FloatRegion>,
    menu: MenuBuilder,
    on_click: SwitchHandler,
    usage: ComponentUse,
}

impl ModeButton {
    /// `on_click` switches the mode and returns the name of the new one.
    #[track_caller]
    pub fn new(
        id: impl Into<ElementId>,
        icon: IconName,
        name: impl Into<SharedString>,
        menu: impl Fn(&mut Window, &mut App) -> Menu + 'static,
        on_click: impl Fn(&mut Window, &mut App) -> SharedString + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            icon,
            name: name.into(),
            on: false,
            size: px(32.),
            icon_size: px(16.),
            color: None,
            style: MorphStyle::default(),
            region: None,
            menu: Rc::new(menu),
            on_click: Rc::new(on_click),
            usage: ComponentUse::new(&MODE),
        }
    }

    /// Highlights the button, for modes that are switched on and off.
    pub fn on(mut self, on: bool) -> Self {
        self.on = on;
        self
    }

    pub fn style(mut self, style: MorphStyle) -> Self {
        self.style = style;
        self
    }

    pub fn size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }

    pub fn icon_size(mut self, size: Pixels) -> Self {
        self.icon_size = size;
        self
    }

    /// Replaces the default color, which is that of text on glass.
    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    /// Opens the menu above this region, which contains the button.
    pub fn over(mut self, region: &FloatRegion) -> Self {
        self.region = Some(region.clone());
        self
    }
}

impl RenderOnce for ModeButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let under = window.use_keyed_state((self.id.clone(), "under"), cx, |_, _| false);
        let is_under = *under.read(cx);
        let menu_id = ElementId::from((self.id.clone(), "menu"));
        let held = floating::is_open(&menu_id, window, cx);
        let theme = cx.theme();
        let (hover, pressed) = (theme.hover, theme.pressed);
        let ink = match (self.on, is_under) {
            (true, _) => theme.accent,
            (false, true) => theme.text,
            (false, false) => self.color.unwrap_or(theme.text_on_glass),
        };
        let button = gpui_base::Button::new(self.id.clone())
            .size(self.size)
            .flex_none()
            .rounded_full()
            .when(held, |button| button.bg(pressed))
            .accessibility_label(self.name.clone())
            .child(MorphIcon::new("icon", self.icon, self.icon_size, ink).style(self.style));
        let on_click = self.on_click;
        let manner = Manner {
            tooltip: Some(self.name.clone()),
            held,
            act: Some(Rc::new(move |window, cx| Some(on_click(window, cx)))),
            on_hover: Some(Rc::new(move |is_over, _, cx| {
                under.update(cx, |under, cx| {
                    *under = is_over;
                    cx.notify();
                });
            })),
            ..Manner::default()
        };
        let (under, radius) = (Under::new(hover, pressed), self.size / 2.);
        let button = manner.apply(&self.id, button, Some(under), radius, window, cx);
        let target = floating::context_over(
            menu_id,
            button.into_any_element(),
            self.region,
            self.menu,
            window,
        );
        let name = self.name;
        self.usage.text(|| name).tag(target)
    }
}

/// Volume change per wheel notch or key press.
const VOLUME_STEP: f32 = 5.;
/// Volume to set when the sound is turned back on and the volume is 0.
const RESTORED: f32 = 50.;

/// The speaker button, which opens a strip with a volume slider over the bar.
/// The mouse wheel changes the volume over both the button and the strip.
#[derive(IntoElement)]
pub struct VolumeButton {
    id: ElementId,
    /// From 0 to 100.
    level: Entity<SliderState>,
    region: FloatRegion,
    size: Pixels,
    icon_size: Pixels,
    color: Option<Hsla>,
    is_muted: Rc<dyn Fn(&App) -> bool>,
    on_mute: MuteHandler,
    on_hold: Option<HoldHandler>,
    usage: ComponentUse,
}

impl VolumeButton {
    /// `level` goes from 0 to 100. The owner keeps it, and also mutes and
    /// unmutes the sound. The strip calls `is_muted` every time it is drawn,
    /// because it stays open while that changes.
    #[track_caller]
    pub fn new(
        id: impl Into<ElementId>,
        level: &Entity<SliderState>,
        region: &FloatRegion,
        is_muted: impl Fn(&App) -> bool + 'static,
        on_mute: impl Fn(bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            level: level.clone(),
            region: region.clone(),
            size: px(32.),
            icon_size: px(16.),
            color: None,
            is_muted: Rc::new(is_muted),
            on_mute: Rc::new(on_mute),
            on_hold: None,
            usage: ComponentUse::new(&VOLUME),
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

    /// Replaces the default color, which is that of text on glass.
    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    /// See [`Slider::on_hold`].
    pub fn on_hold(mut self, handler: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_hold = Some(Rc::new(handler));
        self
    }
}

fn volume_icon(level: f32) -> IconName {
    match level {
        level if level <= 0. => IconName::VolumeX,
        level if level < 50. => IconName::Volume1,
        _ => IconName::Volume2,
    }
}

/// Changes the volume with the mouse wheel, and unmutes the sound.
fn turn(
    event: &ScrollEvent,
    level: &Entity<SliderState>,
    on_mute: &MuteHandler,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let up = match event.delta {
        ScrollDelta::Lines(lines) => lines.y,
        ScrollDelta::Pixels(pixels) => pixels.y.as_f32() / 20.,
    };
    if up == 0. {
        return false;
    }
    step(up.clamp(-1., 1.), level, on_mute, window, cx);
    true
}

/// Raises the volume by `up` steps, or lowers it if negative, and unmutes the
/// sound.
fn step(
    up: f32,
    level: &Entity<SliderState>,
    on_mute: &MuteHandler,
    window: &mut Window,
    cx: &mut App,
) {
    let to = level.read(cx).value().end() + VOLUME_STEP * up;
    level.update(cx, |level, cx| {
        level.set_value(to.clamp(0., 100.).round(), window, cx);
    });
    on_mute(false, window, cx);
    cx.stop_propagation();
}

impl RenderOnce for VolumeButton {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let shown = |muted: bool, level: &Entity<SliderState>, cx: &App| {
            if muted {
                0.
            } else {
                level.read(cx).value().end()
            }
        };
        let muted = (self.is_muted)(cx);
        let now = shown(muted, &self.level, cx);
        let tip = if muted {
            SharedString::from(text::volume_muted())
        } else {
            text::volume(format_args!("{now:.0}")).into()
        };
        let id = ElementId::from((self.id.clone(), "button"));
        let button = BarButton::new(id.clone(), volume_icon(now))
            .size(self.size)
            .icon_size(self.icon_size)
            .tooltip(tip.clone());
        // The volume also changes without the pointer, for example with the output
        // device.
        let correct = canvas(
            move |at, window, cx| floating::correct_tip(&id, at, &tip.into(), window, cx),
            |_, (), _, _| {},
        );
        let button = match self.color {
            Some(color) => button.color(color),
            None => button,
        };
        let radius = cx.theme().radius_bar;
        let (level, is_muted, on_mute) = (
            self.level.clone(),
            self.is_muted.clone(),
            self.on_mute.clone(),
        );
        let on_hold = self.on_hold;
        let popover = Popover::new(self.id, button, move |_, _, cx| {
            let muted = is_muted(cx);
            let now = shown(muted, &level, cx);
            let (toggle, unmute, by_wheel) = (on_mute.clone(), on_mute.clone(), on_mute.clone());
            let (stepped, by_key) = (level.clone(), on_mute.clone());
            let (turned, restored) = (level.clone(), level.clone());
            let theme = cx.theme();
            div()
                .id("volume-strip")
                .debug_selector(|| "volume-strip".into())
                .h(px(48.))
                .pl(px(8.))
                .pr(px(14.))
                .flex()
                .items_center()
                .gap(px(8.))
                .on_scroll(move |event, window, cx| {
                    turn(event, &turned, &by_wheel, window, cx);
                })
                .child(
                    BarButton::new("mute", volume_icon(now))
                        .icon_size(px(17.))
                        .tooltip(if now > 0. {
                            text::mute()
                        } else {
                            text::unmute()
                        })
                        .act(move |window, cx| {
                            toggle(now > 0., window, cx);
                            // At volume 0 there is no volume to return to.
                            if now <= 0. && restored.read(cx).value().end() <= 0. {
                                restored.update(cx, |level, cx| {
                                    level.set_value(RESTORED, window, cx);
                                });
                            }
                            None
                        }),
                )
                .child(
                    div()
                        .w(px(150.))
                        .px(px(6.))
                        // Grabbing the slider unmutes the sound.
                        .capture_any_mouse_down(move |_: &MouseDownEvent, window, cx| {
                            unmute(false, window, cx);
                        })
                        // On its own the slider would move in steps of 1.
                        .capture_key_down(move |event, window, cx| {
                            let up = match event.keystroke.key.as_str() {
                                "right" | "up" => 1.,
                                "left" | "down" => -1.,
                                _ => return,
                            };
                            step(up, &stepped, &by_key, window, cx);
                        })
                        .child(Slider::new(&level).held_by(on_hold.clone())),
                )
                .child(
                    div()
                        .flex_none()
                        .w(px(26.))
                        .flex()
                        .justify_end()
                        .text_size(theme.text_small)
                        .font_weight(FontWeight::SEMIBOLD)
                        .font_features(format::tabular())
                        .child(format!("{now:.0}")),
                )
        })
        .over(&self.region)
        .radius(radius);
        let (level, on_mute) = (self.level, self.on_mute);
        let bounds = Rc::new(Cell::new(Bounds::default()));
        let at = bounds.clone();
        let button = div()
            .id("volume-wheel")
            .relative()
            .on_scroll(move |event, window, cx| {
                // An open strip already shows the volume.
                let is_told = floating::is_anything_open(window, cx);
                if turn(event, &level, &on_mute, window, cx) && !is_told {
                    let now = level.read(cx).value().end();
                    let text = text::volume(format_args!("{now:.0}"));
                    floating::flash_tip(&"volume-wheel".into(), at.get(), text, window, cx);
                }
            })
            .child(popover)
            .child(correct.absolute().inset_0());
        self.usage
            .props(|| format!("level={now:.0}"))
            .tag(floating::measured(button, bounds))
    }
}
