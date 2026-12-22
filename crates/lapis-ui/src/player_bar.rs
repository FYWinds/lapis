use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, ElementId, Entity, FontWeight, Hsla, IntoElement, MouseDownEvent,
    Pixels, RenderOnce, ScrollDelta, ScrollEvent, SharedString, Window, black, div, prelude::*, px,
    white,
};
use gpui_base::slider::SliderState;
use gpui_base::transition;

use crate::Spinner;
use crate::bar_button::tipped;
use crate::rim::ProgressRim;
use crate::seek_bar::{Dragged, Naming, Progress, SeekBar};
use crate::swap::{CoverSwap, swap};
use crate::{
    ActiveTheme, BarButton, ComponentMeta, ComponentUse, CoverArt, FloatRegion, Glass, Icon,
    IconName, LinkText, Menu, MorphIcon, MorphStyle, Popover, Slider, component_meta, floating,
    focus, format, motion,
};

static META: ComponentMeta = component_meta!("PlayerBar");
static MODE: ComponentMeta = component_meta!("ModeButton");
static VOLUME: ComponentMeta = component_meta!("VolumeButton");

type Act = Rc<dyn Fn(&mut Window, &mut App)>;
type MenuBuilder = Rc<dyn Fn(&mut Window, &mut App) -> Menu>;
type SeekHandler = Rc<dyn Fn(f32, &mut Window, &mut App)>;
type SwitchHandler = Rc<dyn Fn(&mut Window, &mut App) -> SharedString>;
type MuteHandler = Rc<dyn Fn(bool, &mut Window, &mut App)>;

/// A track that loads for less than this does not say so.
const PATIENCE: Duration = Duration::from_millis(300);

/// The bar along the bottom of the window: what is playing, the transport
/// controls, and along its rim where playback is.
///
/// It fills its parent. What opens from its buttons floats over the whole bar:
/// give the [`FloatRegion`] the bar was made with to the menus put into it.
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

/// How a track that should play is doing.
#[derive(Clone, Default)]
pub enum BarState {
    #[default]
    Sounding,
    /// No sound yet.
    Loading,
    Failed(Trouble),
}

/// Why a track does not play, and a second try.
#[derive(Clone)]
pub struct Trouble {
    pub icon: IconName,
    pub text: SharedString,
    pub retry: Act,
}

/// A name that leads somewhere.
#[derive(Clone)]
pub struct Link {
    pub name: SharedString,
    pub open: Option<Act>,
}

impl Link {
    /// A name that leads nowhere.
    pub fn plain(name: impl Into<SharedString>) -> Self {
        Self {
            name: name.into(),
            open: None,
        }
    }

    pub fn new(
        name: impl Into<SharedString>,
        open: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            name: name.into(),
            open: Some(Rc::new(open)),
        }
    }
}

impl PartialEq for Link {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name && self.open.is_some() == other.open.is_some()
    }
}

/// Several names in one line, each with a link of its own.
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
        let mut line = LinkText::new(self.id);
        for (index, link) in self.links.iter().enumerate() {
            if index > 0 {
                line = line.text(" / ");
            }
            line = match link.open.clone() {
                Some(open) => line.link(link.name.clone(), move |window, cx| open(window, cx)),
                None => line.text(link.name.clone()),
            };
        }
        line
    }
}

/// What the player bar says about the track that plays.
pub struct NowPlaying {
    pub cover: CoverArt,
    pub title: Link,
    pub artists: Rc<[Link]>,
    pub progress: Progress,
    pub state: BarState,
    /// What stands behind the title: a [`QualityMark`](crate::QualityMark) and
    /// a [`LikeButton`](crate::LikeButton).
    pub marks: Vec<AnyElement>,
    /// What a click on the cover does.
    pub open: Act,
    /// Where the cover is, for what takes it from there; it is not drawn while
    /// it is away.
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

    /// Without it the bar is that of an empty queue.
    pub fn now(mut self, now: Option<NowPlaying>) -> Self {
        self.now = now;
        self
    }

    pub fn playing(mut self, playing: bool) -> Self {
        self.playing = playing;
        self
    }

    /// A panel says what plays: there is a plain progress bar in its place.
    pub fn panel_open(mut self, open: bool) -> Self {
        self.panel_open = open;
        self
    }

    /// What a moment of the track is called, for the tip that says its time.
    pub fn naming(mut self, naming: impl Fn(Duration) -> Option<SharedString> + 'static) -> Self {
        self.naming = Some(Rc::new(naming));
        self
    }

    /// The control left of the transport buttons: a [`ModeButton`].
    pub fn mode(mut self, mode: impl IntoElement) -> Self {
        self.mode = Some(mode.into_any_element());
        self
    }

    /// The button before the one that plays.
    pub fn back(mut self, back: impl IntoElement) -> Self {
        self.back = Some(back.into_any_element());
        self
    }

    /// The button after the one that plays.
    pub fn forward(mut self, forward: impl IntoElement) -> Self {
        self.forward = Some(forward.into_any_element());
        self
    }

    /// The control right of the transport buttons: a [`VolumeButton`].
    pub fn volume(mut self, volume: impl IntoElement) -> Self {
        self.volume = Some(volume.into_any_element());
        self
    }

    /// Adds a control after the times.
    pub fn tool(mut self, tool: impl IntoElement) -> Self {
        self.tools.push(tool.into_any_element());
        self
    }

    pub fn on_play_pause(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_play_pause = Some(Rc::new(handler));
        self
    }

    /// Called with a position from 0 to 1 when the user lets go of the
    /// progress.
    pub fn on_seek(mut self, handler: impl Fn(f32, &mut Window, &mut App) + 'static) -> Self {
        self.on_seek = Some(Rc::new(handler));
        self
    }
}

/// How the large button in the middle looks.
struct Disc {
    size: f32,
    icon: f32,
    ink: Hsla,
    /// At rest, under the pointer and pressed.
    grounds: [Hsla; 3],
    /// Around it under the pointer.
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

/// The large button in the middle. `None` for `playing`: nothing to play.
fn play_button(
    look: Disc,
    playing: Option<bool>,
    loading: bool,
    failed: bool,
    act: Option<Act>,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let began = window.use_keyed_state("loading-since", cx, |_, _| None::<Instant>);
    let since = began.update(cx, |began, _| {
        *began = loading.then(|| began.unwrap_or_else(Instant::now));
        *began
    });
    let waits = since.is_some_and(|since| {
        let elapsed = since.elapsed();
        if elapsed < PATIENCE {
            // Looks again when it has taken too long.
            let view = window.current_view();
            window
                .spawn(cx, async move |cx| {
                    cx.background_executor().timer(PATIENCE - elapsed).await;
                    let _ = cx.update(|_, cx| cx.notify(view));
                })
                .detach();
        }
        elapsed >= PATIENCE
    });
    let handle = focus::focus_of(&"play-pause".into(), window, cx);
    let ring = focus::focus_ring(&handle, px(look.size / 2.), window, cx);
    let Disc { ink, icon, .. } = look;
    let [ground, hover, pressed] = look.grounds;
    let is_playing = playing == Some(true);
    let button = gpui_base::Button::new("play-pause")
        .relative()
        .track_focus(&handle)
        .key_context(focus::PRESSED)
        .children(ring)
        .flex_none()
        .size(px(look.size))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(ground)
        .group("play-pause")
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
        .map(|button| {
            if playing.is_some() {
                button
                    .hover(move |style| style.bg(hover))
                    .active(move |style| style.bg(pressed))
            } else {
                button.opacity(0.35)
            }
        })
        .when_some(act.filter(|_| playing.is_some()), |button, act| {
            button.on_click(move |_, window, cx| act(window, cx))
        })
        .child(if waits {
            Spinner::new(px(icon + 1.), ink).into_any_element()
        } else if is_playing {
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
    let text = playing.map(|playing| {
        let text = match (failed, waits, playing) {
            (true, ..) => "再试一次",
            (_, true, _) => "正在加载，点一下停住",
            (.., true) => "暂停",
            (.., false) => "播放",
        };
        text.into()
    });
    tipped("play-pause-tip".into(), button, text).0
}

/// The button that plays and pauses, as a disc in the colour of the text around
/// it: for where the background has colours of its own.
#[derive(IntoElement)]
pub struct PlayDisc {
    look: Disc,
    playing: bool,
    state: BarState,
    act: Act,
}

impl PlayDisc {
    /// `ink` is the colour of what is behind it.
    pub fn new(
        size: Pixels,
        ink: Hsla,
        playing: bool,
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
}

impl RenderOnce for PlayDisc {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let is_loading = matches!(self.state, BarState::Loading);
        let has_failed = matches!(self.state, BarState::Failed(_));
        play_button(
            self.look,
            Some(self.playing),
            is_loading && self.playing,
            has_failed,
            Some(self.act),
            window,
            cx,
        )
    }
}

/// The reason a track does not play, with a way to try again.
#[derive(IntoElement)]
pub struct TroubleLine(pub Trouble);

impl RenderOnce for TroubleLine {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (accent, hover) = (theme.accent, theme.accent_hover);
        let Trouble { icon, text, retry } = self.0;
        div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(5.))
            .text_color(theme.text)
            .child(Icon::new(icon).size(px(13.)).color(theme.danger))
            .child(div().min_w_0().truncate().child(text))
            .child(
                div()
                    .id("retry")
                    .flex_none()
                    .ml(px(3.))
                    .cursor_pointer()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(accent)
                    .hover(move |style| style.text_color(hover).underline())
                    .on_click(move |_, window, cx| retry(window, cx))
                    .child("重试"),
            )
    }
}

/// The cover, the title and who made it.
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
        .when(now.is_away, |cover| cover.invisible())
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
    let cover = tipped("open-player-tip".into(), cover, Some("打开播放页".into())).0;
    let second = match now.state {
        BarState::Failed(trouble) => TroubleLine(trouble).into_any_element(),
        BarState::Sounding | BarState::Loading => Links::new("artists", artists).into_any_element(),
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

/// What stands in the place of [`about`] while a panel says the same.
fn seeker(
    progress: Progress,
    dragged: &Dragged,
    naming: Option<Naming>,
    on_seek: SeekHandler,
    cx: &App,
) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let at = dragged
        .get()
        .map_or(progress.at, |fraction| progress.length.mul_f32(fraction));
    let time = |time: Duration| {
        div()
            .flex_none()
            .min_w(px(28.))
            .text_size(theme.text_caption)
            .text_color(theme.text_on_glass)
            .font_features(format::tabular())
            .child(format::clock(time))
    };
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
        .gap(px(10.))
        .child(time(at))
        .child(div().flex_1().min_w_0().max_w(px(360.)).child(bar))
        .child(time(progress.length))
}

impl RenderOnce for PlayerBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // Everything but the button in the middle comes and goes together.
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
        let dragged = window
            .use_keyed_state((self.id.clone(), "drag"), cx, |_, _| Dragged::default())
            .read(cx)
            .clone();
        let state = self.now.as_ref().map(|now| now.state.clone());
        let is_loading = matches!(state, Some(BarState::Loading));
        let has_failed = matches!(state, Some(BarState::Failed(_)));
        let is_sounding = matches!(state, Some(BarState::Sounding));
        let title = (self.now.as_ref()).map(|now| now.title.name.clone());
        let progress = self.now.as_ref().map(|now| now.progress);

        let play = play_button(
            Disc::of_bar(self.now.is_some(), cx),
            self.now.as_ref().map(|_| self.playing),
            is_loading && self.playing,
            has_failed,
            self.on_play_pause,
            window,
            cx,
        );
        let left = self.now.map(|now| {
            let (on_seek, naming) = (self.on_seek.clone(), self.naming.clone());
            let seeker = on_seek
                .filter(|_| beside > 0.)
                .map(|on_seek| seeker(now.progress, &dragged, naming, on_seek, cx));
            let about = (beside < 1.).then(|| about(now, window, cx));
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
            let at = dragged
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

        // It is the light of a sound: there is none while nothing sounds.
        let lit = there * (1. - beside);
        let rim = progress
            .zip(self.on_seek)
            .filter(|_| is_sounding && lit > 0.)
            .map(|(progress, on_seek)| {
                ProgressRim::new(
                    "progress",
                    progress,
                    dragged.clone(),
                    theme.radius_bar,
                    move |to, window, cx| on_seek(to, window, cx),
                )
                .naming(self.naming)
                .opacity(lit)
            });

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
            .child(Glass::large(theme.radius_bar).pane(cx))
            .child(self.region.measure())
            // The outer two share what the transport leaves, so that it stays
            // in the middle.
            .child(div().relative().flex_1().h_full().min_w_0().children(left))
            .child(div().relative().child(transport))
            .child(div().relative().flex_1().min_w_0().children(tools))
            // Last, so it is above the controls where they overlap its reach.
            .children(rim);

        let playing = self.playing;
        self.usage
            .props(|| format!("playing={playing}"))
            .text(|| title.unwrap_or_default())
            .tag(bar)
    }
}

/// The button that goes through the play modes. Its icon turns into the next
/// one, a click says the name of the mode it switched to, and a right click
/// lists them all.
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
    /// `on_click` switches and returns the name of the mode it switched to.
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

    /// The mode is one that is switched on and off.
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

    /// Instead of that of text on glass.
    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    /// The menu opens above this region, which the button is part of.
    pub fn over(mut self, region: &FloatRegion) -> Self {
        self.region = Some(region.clone());
        self
    }
}

impl RenderOnce for ModeButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let under = window.use_keyed_state((self.id.clone(), "under"), cx, |_, _| false);
        let is_under = *under.read(cx);
        let handle = focus::focus_of(&self.id, window, cx);
        let ring = focus::focus_ring(&handle, self.size / 2., window, cx);
        let theme = cx.theme();
        let menu_id = ElementId::from((self.id.clone(), "menu"));
        let held = floating::is_open(&menu_id, cx);
        let (hover, pressed) = (theme.hover, theme.pressed);
        let ink = match (self.on, is_under) {
            (true, _) => theme.accent,
            (false, true) => theme.text,
            (false, false) => self.color.unwrap_or(theme.text_on_glass),
        };
        let bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
        let (tip_id, tip_text, tip_at) = (self.id.clone(), self.name.clone(), bounds.clone());
        let (flash_id, flash_at, on_click) = (self.id.clone(), bounds.clone(), self.on_click);
        let button = gpui_base::Button::new(self.id.clone())
            .relative()
            .track_focus(&handle)
            .key_context(focus::PRESSED)
            .children(ring)
            .size(self.size)
            .flex_none()
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .when(held, |button| button.bg(pressed))
            .hover(move |style| style.bg(hover))
            .active(move |style| style.bg(pressed))
            .on_hover(move |hovered, window, cx| {
                under.update(cx, |under, cx| {
                    *under = *hovered;
                    cx.notify();
                });
                floating::hover_tip(&tip_id, tip_at.get(), &tip_text, *hovered, window, cx);
            })
            .on_click(move |_, window, cx| {
                let name = on_click(window, cx);
                floating::flash_tip(&flash_id, flash_at.get(), name, window, cx);
            })
            .child(MorphIcon::new("icon", self.icon, self.icon_size, ink).style(self.style));
        let menu = self.menu;
        let target = floating::context_over(
            menu_id,
            floating::measured(button, bounds).into_any_element(),
            self.region,
            menu,
        );
        let name = self.name;
        self.usage.text(|| name).tag(target)
    }
}

/// How far one notch of the wheel turns the volume.
const VOLUME_STEP: f32 = 5.;
/// Where the volume goes when the sound is turned on again and there was none.
const RESTORED: f32 = 50.;

/// The speaker, which opens a strip with a slider over the bar. The wheel over
/// the button or the strip changes the volume too.
#[derive(IntoElement)]
pub struct VolumeButton {
    id: ElementId,
    /// From 0 to 100.
    level: Entity<SliderState>,
    muted: bool,
    region: FloatRegion,
    size: Pixels,
    icon_size: Pixels,
    color: Option<Hsla>,
    is_muted: Rc<dyn Fn(&App) -> bool>,
    on_mute: MuteHandler,
    usage: ComponentUse,
}

impl VolumeButton {
    /// `level` goes from 0 to 100 and is kept by the owner, who also turns the
    /// sound off and on. `is_muted` is asked by the strip, which stays open
    /// while that changes.
    #[track_caller]
    pub fn new(
        id: impl Into<ElementId>,
        level: &Entity<SliderState>,
        region: &FloatRegion,
        muted: bool,
        is_muted: impl Fn(&App) -> bool + 'static,
        on_mute: impl Fn(bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            level: level.clone(),
            muted,
            region: region.clone(),
            size: px(32.),
            icon_size: px(16.),
            color: None,
            is_muted: Rc::new(is_muted),
            on_mute: Rc::new(on_mute),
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

    /// Instead of that of text on glass.
    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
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

/// Changes the volume by the wheel, and turns the sound back on.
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

/// Goes a step louder or, below nothing, quieter.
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
        let now = shown(self.muted, &self.level, cx);
        let button = BarButton::new((self.id.clone(), "button"), volume_icon(now))
            .size(self.size)
            .icon_size(self.icon_size)
            .tooltip(if self.muted {
                "音量（已静音）".to_owned()
            } else {
                format!("音量 {now:.0}")
            });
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
        let popover = Popover::new(self.id, button, move |_, _, cx| {
            let muted = is_muted(cx);
            let now = shown(muted, &level, cx);
            let (toggle, unmute, by_wheel) = (on_mute.clone(), on_mute.clone(), on_mute.clone());
            let (stepped, by_key) = (level.clone(), on_mute.clone());
            let (turned, restored) = (level.clone(), level.clone());
            let theme = cx.theme();
            div()
                .id("volume-strip")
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
                        .tooltip(if now > 0. { "静音" } else { "取消静音" })
                        .act(move |window, cx| {
                            toggle(now > 0., window, cx);
                            // Turned down to nothing, there is no volume to go
                            // back to.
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
                        // Taking hold of the slider turns the sound back on.
                        .capture_any_mouse_down(move |_: &MouseDownEvent, window, cx| {
                            unmute(false, window, cx);
                        })
                        // The slider alone would go one at a time.
                        .capture_key_down(move |event, window, cx| {
                            let up = match event.keystroke.key.as_str() {
                                "right" | "up" => 1.,
                                "left" | "down" => -1.,
                                _ => return,
                            };
                            step(up, &stepped, &by_key, window, cx);
                        })
                        .child(Slider::new(&level)),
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
            .on_scroll(move |event, window, cx| {
                if turn(event, &level, &on_mute, window, cx) {
                    let now = level.read(cx).value().end();
                    let text = format!("音量 {now:.0}");
                    floating::flash_tip(&"volume-wheel".into(), at.get(), text, window, cx);
                }
            })
            .child(popover);
        self.usage
            .props(|| format!("level={now:.0}"))
            .tag(floating::measured(button, bounds))
    }
}
