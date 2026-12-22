use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, Bounds, ClickEvent, ElementId, Entity, FontWeight, IntoElement,
    MouseDownEvent, Pixels, RenderOnce, ScrollDelta, ScrollEvent, SharedString, Window, div,
    prelude::*, px,
};
use gpui_base::slider::SliderState;

use crate::rim::ProgressRim;
use crate::{
    ActiveTheme, Badge, BadgeTone, ButtonVariant, ComponentMeta, ComponentUse, Cover, CoverArt,
    DropdownMenu, FloatRegion, Glass, IconButton, IconName, Menu, MenuTrigger, MorphIcon,
    MorphStyle, Popover, Slider, component_meta, floating, format,
};

static META: ComponentMeta = component_meta!("PlayerBar");
static MODE: ComponentMeta = component_meta!("ModeButton");
static VOLUME: ComponentMeta = component_meta!("VolumeButton");

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;
type MenuBuilder = Rc<dyn Fn(&mut Window, &mut App) -> Menu>;
type SeekHandler = Box<dyn Fn(f32, &mut Window, &mut App)>;
type SwitchHandler = Rc<dyn Fn(&mut Window, &mut App) -> SharedString>;
type MuteHandler = Rc<dyn Fn(bool, &mut Window, &mut App)>;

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
    mode: Option<AnyElement>,
    volume: Option<AnyElement>,
    tools: Vec<AnyElement>,
    on_play_pause: Option<ClickHandler>,
    on_like: Option<ClickHandler>,
    on_previous: Option<ClickHandler>,
    on_next: Option<ClickHandler>,
    on_seek: Option<SeekHandler>,
    usage: ComponentUse,
}

/// What the player bar says about the track that plays.
#[derive(Clone, Default)]
pub struct NowPlaying {
    pub cover: CoverArt,
    pub title: SharedString,
    pub artists: SharedString,
    pub liked: bool,
    pub position: Duration,
    pub length: Duration,
    /// The quality it plays in, whether that is one worth showing off, and the
    /// menu that changes it.
    pub quality: Option<QualityMark>,
}

#[derive(Clone)]
pub struct QualityMark {
    label: SharedString,
    golden: bool,
    menu: MenuBuilder,
}

impl QualityMark {
    pub fn new(
        label: impl Into<SharedString>,
        golden: bool,
        menu: impl Fn(&mut Window, &mut App) -> Menu + 'static,
    ) -> Self {
        Self {
            label: label.into(),
            golden,
            menu: Rc::new(menu),
        }
    }
}

impl PlayerBar {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, region: &FloatRegion) -> Self {
        Self {
            id: id.into(),
            region: region.clone(),
            playing: false,
            now: None,
            mode: None,
            volume: None,
            tools: Vec::new(),
            on_play_pause: None,
            on_like: None,
            on_previous: None,
            on_next: None,
            on_seek: None,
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

    /// The control left of the transport buttons: a [`ModeButton`].
    pub fn mode(mut self, mode: impl IntoElement) -> Self {
        self.mode = Some(mode.into_any_element());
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

    pub fn on_play_pause(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_play_pause = Some(Box::new(handler));
        self
    }

    pub fn on_like(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_like = Some(Box::new(handler));
        self
    }

    pub fn on_previous(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_previous = Some(Box::new(handler));
        self
    }

    pub fn on_next(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_next = Some(Box::new(handler));
        self
    }

    /// Called with a position from 0 to 1 when the user lets go of the rim.
    pub fn on_seek(mut self, handler: impl Fn(f32, &mut Window, &mut App) + 'static) -> Self {
        self.on_seek = Some(Box::new(handler));
        self
    }
}

fn with_handler(button: IconButton, handler: Option<ClickHandler>) -> IconButton {
    match handler {
        Some(handler) => button.on_click(handler),
        None => button.disabled(true),
    }
}

/// The mark for the quality of what plays, which opens the choice of one.
#[derive(IntoElement)]
struct QualityButton {
    label: SharedString,
    golden: bool,
    held: bool,
    on_click: Option<ClickHandler>,
}

impl MenuTrigger for QualityButton {
    fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(handler));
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
        let hover = theme.hover;
        div()
            .id("quality")
            .when(self.held, |mark| mark.bg(theme.pressed))
            .flex_none()
            .rounded(theme.radius_xs)
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .when_some(self.on_click, |mark, on_click| mark.on_click(on_click))
            .child(Badge::new(self.label).tone(if self.golden {
                BadgeTone::Gold
            } else {
                BadgeTone::Neutral
            }))
    }
}

impl RenderOnce for PlayerBar {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let secondary = theme.text_on_glass;
        let idle = self.now.is_none();

        let left = match &self.now {
            Some(now) => {
                let mut like = with_handler(
                    IconButton::new(
                        "like",
                        if now.liked {
                            IconName::HeartFilled
                        } else {
                            IconName::Heart
                        },
                    )
                    .size(px(26.))
                    .icon_size(px(15.))
                    .color(secondary)
                    .tooltip(if now.liked { "取消喜欢" } else { "喜欢" }),
                    self.on_like,
                );
                if now.liked {
                    like = like.color(theme.accent);
                }
                let quality = now.quality.clone().map(|mark| {
                    DropdownMenu::new(
                        "quality-menu",
                        QualityButton {
                            label: mark.label,
                            golden: mark.golden,
                            held: false,
                            on_click: None,
                        },
                        move |window, cx| (mark.menu)(window, cx),
                    )
                    .over(&self.region)
                });
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(Cover::new(now.cover.clone(), px(48.)).radius(theme.radius_lg))
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(now.title.clone()),
                                    )
                                    .children(quality)
                                    .child(like),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(theme.text_small)
                                    .text_color(secondary)
                                    .child(now.artists.clone()),
                            ),
                    )
            }
            None => div()
                .pl(px(12.))
                .text_color(secondary)
                .child("还没有在放的歌"),
        };

        let play_pause = with_handler(
            IconButton::new(
                "play-pause",
                if self.playing {
                    IconName::PauseFilled
                } else {
                    IconName::PlayFilled
                },
            )
            .variant(ButtonVariant::Primary)
            .size(px(40.))
            .icon_size(px(17.))
            .disabled(idle)
            .tooltip(if self.playing { "暂停" } else { "播放" }),
            self.on_play_pause,
        );
        let skip = |id: &'static str, icon: IconName, tooltip: &'static str| {
            IconButton::new(id, icon)
                .icon_size(px(17.))
                .color(theme.text)
                .disabled(idle)
                .tooltip(tooltip)
        };
        let transport = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.))
            .children(self.mode)
            .child(with_handler(
                skip("previous", IconName::SkipBackFilled, "上一首"),
                self.on_previous,
            ))
            .child(play_pause)
            .child(with_handler(
                skip("next", IconName::SkipForwardFilled, "下一首"),
                self.on_next,
            ))
            .children(self.volume);

        let times = self.now.as_ref().map(|now| {
            div()
                .flex_none()
                .mr(px(8.))
                .text_size(theme.text_small)
                .text_color(secondary)
                .whitespace_nowrap()
                .child(format!(
                    "{} / {}",
                    format::clock(now.position),
                    format::clock(now.length)
                ))
        });
        let tools = div()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(2.))
            .children(times)
            .children(self.tools);

        let rim = self.now.as_ref().zip(self.on_seek).map(|(now, on_seek)| {
            let length = now.length.as_secs_f32().max(0.001);
            ProgressRim::new(
                "progress",
                now.position.as_secs_f32() / length,
                now.length,
                theme.radius_bar,
                on_seek,
            )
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
            .child(div().relative().flex_1().min_w_0().child(left))
            .child(div().relative().child(transport))
            .child(div().relative().flex_1().min_w_0().child(tools))
            // Last, so it is above the controls where they overlap its reach.
            .children(rim);

        let (playing, title) = (
            self.playing,
            self.now.map(|now| now.title).unwrap_or_default(),
        );
        self.usage
            .props(|| format!("playing={playing}"))
            .text(|| title)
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
            style: MorphStyle::default(),
            region: None,
            menu: Rc::new(menu),
            on_click: Rc::new(on_click),
            usage: ComponentUse::new(&MODE),
        }
    }

    pub fn style(mut self, style: MorphStyle) -> Self {
        self.style = style;
        self
    }

    /// The menu opens above this region, which the button is part of.
    pub fn over(mut self, region: &FloatRegion) -> Self {
        self.region = Some(region.clone());
        self
    }
}

impl RenderOnce for ModeButton {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let menu_id = ElementId::from((self.id.clone(), "menu"));
        let held = floating::is_open(&menu_id, cx);
        let (hover, pressed) = (theme.hover, theme.pressed);
        let ink = theme.text_on_glass;
        let bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
        let (tip_id, tip_text, tip_at) = (self.id.clone(), self.name.clone(), bounds.clone());
        let (flash_id, flash_at, on_click) = (self.id.clone(), bounds.clone(), self.on_click);
        let button = div()
            .id(self.id.clone())
            .size(px(32.))
            .flex_none()
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .when(held, |button| button.bg(pressed))
            .hover(move |style| style.bg(hover))
            .active(move |style| style.bg(pressed))
            .on_hover(move |hovered, window, cx| {
                floating::hover_tip(&tip_id, tip_at.get(), &tip_text, *hovered, window, cx);
            })
            .on_click(move |_, window, cx| {
                let name = on_click(window, cx);
                floating::flash_tip(&flash_id, flash_at.get(), name, window, cx);
            })
            .child(MorphIcon::new("icon", self.icon, px(16.), ink).style(self.style));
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

/// The speaker, which opens a strip with a slider over the bar. The wheel over
/// the button or the strip changes the volume too.
#[derive(IntoElement)]
pub struct VolumeButton {
    id: ElementId,
    /// From 0 to 100.
    level: Entity<SliderState>,
    muted: bool,
    region: FloatRegion,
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
            is_muted: Rc::new(is_muted),
            on_mute: Rc::new(on_mute),
            usage: ComponentUse::new(&VOLUME),
        }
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
) {
    let up = match event.delta {
        ScrollDelta::Lines(lines) => lines.y,
        ScrollDelta::Pixels(pixels) => pixels.y.as_f32() / 20.,
    };
    if up == 0. {
        return;
    }
    let to = level.read(cx).value().end() + VOLUME_STEP * up.clamp(-1., 1.);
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
        let button = IconButton::new("volume", volume_icon(now))
            .icon_size(px(16.))
            .color(cx.theme().text_on_glass)
            .tooltip(if self.muted {
                "音量（已静音）".to_owned()
            } else {
                format!("音量 {now:.0}")
            });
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
            let turned = level.clone();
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
                    IconButton::new("mute", volume_icon(now))
                        .icon_size(px(17.))
                        .on_click(move |_, window, cx| toggle(!muted, window, cx)),
                )
                .child(
                    div()
                        .w(px(150.))
                        .px(px(6.))
                        // Taking hold of the slider turns the sound back on.
                        .capture_any_mouse_down(move |_: &MouseDownEvent, window, cx| {
                            unmute(false, window, cx);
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
                        .child(format!("{now:.0}")),
                )
        })
        .over(&self.region)
        .radius(radius);
        let (level, on_mute) = (self.level, self.on_mute);
        let button = div()
            .id("volume-wheel")
            .on_scroll(move |event, window, cx| {
                turn(event, &level, &on_mute, window, cx);
            })
            .child(popover);
        self.usage.props(|| format!("level={now:.0}")).tag(button)
    }
}
