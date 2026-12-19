use gpui::{
    AnyElement, App, ClickEvent, ElementId, Entity, FontWeight, IntoElement, RenderOnce,
    SharedString, StyleRefinement, Window, div, prelude::*, px, relative,
};
use gpui_base::slider::SliderState;
use gpui_base::{SliderIndicator, SliderThumb, SliderTrack, spring};

use crate::{
    ActiveTheme, Badge, BadgeTone, ButtonVariant, ComponentMeta, ComponentUse, Cover, IconButton,
    IconName, component_meta, motion,
};

static META: ComponentMeta = component_meta!("PlayerBar");

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// What happens when the queue runs out or a track ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Repeat {
    #[default]
    Off,
    /// Start the queue over.
    All,
    /// Play the same track again.
    One,
}

impl Repeat {
    /// The mode the repeat button switches to.
    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::All,
            Self::All => Self::One,
            Self::One => Self::Off,
        }
    }
}

/// Height of the hit area of the seek line; the line itself is thinner.
const SEEK_HIT: f32 = 14.;
const SEEK_GROUP: &str = "player-bar-seek";

/// The bar along the bottom of the page: what is playing, the transport
/// controls, and where playback is.
///
/// The position is a slider state the owner creates with a range of 0 to 1
/// and keeps in step with the player; dragging it is how the user seeks.
#[derive(IntoElement)]
pub struct PlayerBar {
    id: ElementId,
    seek: Entity<SliderState>,
    seeking: bool,
    cover: u64,
    title: SharedString,
    artists: SharedString,
    quality: Option<SharedString>,
    playing: bool,
    liked: bool,
    shuffle: bool,
    repeat: Repeat,
    elapsed: SharedString,
    duration: SharedString,
    tools: Vec<AnyElement>,
    on_play_pause: Option<ClickHandler>,
    on_like: Option<ClickHandler>,
    on_previous: Option<ClickHandler>,
    on_next: Option<ClickHandler>,
    on_shuffle: Option<ClickHandler>,
    on_repeat: Option<ClickHandler>,
    usage: ComponentUse,
}

impl PlayerBar {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, seek: &Entity<SliderState>) -> Self {
        Self {
            id: id.into(),
            seek: seek.clone(),
            seeking: false,
            cover: 0,
            title: SharedString::default(),
            artists: SharedString::default(),
            quality: None,
            playing: false,
            liked: false,
            shuffle: false,
            repeat: Repeat::default(),
            elapsed: SharedString::default(),
            duration: SharedString::default(),
            tools: Vec::new(),
            on_play_pause: None,
            on_like: None,
            on_previous: None,
            on_next: None,
            on_shuffle: None,
            on_repeat: None,
            usage: ComponentUse::new(&META),
        }
    }

    /// The user is dragging the seek line: it stays thick and follows the
    /// pointer exactly.
    pub fn seeking(mut self, seeking: bool) -> Self {
        self.seeking = seeking;
        self
    }

    /// Seed of the placeholder artwork.
    pub fn cover(mut self, seed: u64) -> Self {
        self.cover = seed;
        self
    }

    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = title.into();
        self
    }

    pub fn artists(mut self, artists: impl Into<SharedString>) -> Self {
        self.artists = artists.into();
        self
    }

    /// A mark for the quality of the stream, such as "无损".
    pub fn quality(mut self, quality: impl Into<SharedString>) -> Self {
        self.quality = Some(quality.into());
        self
    }

    pub fn playing(mut self, playing: bool) -> Self {
        self.playing = playing;
        self
    }

    pub fn liked(mut self, liked: bool) -> Self {
        self.liked = liked;
        self
    }

    pub fn shuffle(mut self, shuffle: bool) -> Self {
        self.shuffle = shuffle;
        self
    }

    pub fn repeat(mut self, repeat: Repeat) -> Self {
        self.repeat = repeat;
        self
    }

    /// Both times already formatted, such as `0:47` and `3:45`.
    pub fn times(
        mut self,
        elapsed: impl Into<SharedString>,
        duration: impl Into<SharedString>,
    ) -> Self {
        self.elapsed = elapsed.into();
        self.duration = duration.into();
        self
    }

    /// Adds a control after the times: volume, queue and the like.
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

    pub fn on_shuffle(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_shuffle = Some(Box::new(handler));
        self
    }

    pub fn on_repeat(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_repeat = Some(Box::new(handler));
        self
    }
}

fn with_handler(button: IconButton, handler: Option<ClickHandler>) -> IconButton {
    match handler {
        Some(handler) => button.on_click(handler),
        None => button,
    }
}

impl RenderOnce for PlayerBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let position = self.seek.read(cx).percentage().end;
        // Playback glides the line along; a drag moves it at once.
        let shown = if self.seeking {
            position
        } else {
            spring(
                (self.id.clone(), "position"),
                position,
                motion::quick(),
                window,
                cx,
            )
        };
        let theme = cx.theme();

        // The line is 2px at rest and grows under the pointer or while dragged.
        let seeking = self.seeking;
        let line_top = |thick: bool| px((SEEK_HIT - if thick { 4. } else { 2. }) / 2.);
        let line_height = |thick: bool| px(if thick { 4. } else { 2. });
        let thick = move |style: StyleRefinement| style.top(line_top(true)).h(line_height(true));
        let rail_color = theme.track;
        let seek_line = gpui_base::Slider::new(&self.seek)
            .absolute()
            .top(px(-SEEK_HIT / 2.))
            .left_0()
            .w_full()
            .h(px(SEEK_HIT))
            .child(
                SliderTrack::new(&self.seek)
                    .group(SEEK_GROUP)
                    // Its upper half lies over the page: what is there must
                    // not react to the pointer, but still scrolls.
                    .block_mouse_except_scroll()
                    .relative()
                    .size_full()
                    .cursor_pointer()
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .w_full()
                            .top(line_top(seeking))
                            .h(line_height(seeking))
                            .bg(if seeking { rail_color } else { theme.divider })
                            .group_hover(SEEK_GROUP, move |style| thick(style).bg(rail_color)),
                    )
                    .child(
                        // Spans the whole track: the slider maps the pointer
                        // onto its bounds.
                        SliderIndicator::new(&self.seek)
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full()
                            .child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .right(relative(1. - shown))
                                    .top(line_top(seeking))
                                    .h(line_height(seeking))
                                    .bg(theme.accent)
                                    .group_hover(SEEK_GROUP, thick),
                            ),
                    )
                    .child(
                        SliderThumb::new(&self.seek)
                            .absolute()
                            .top(px((SEEK_HIT - 12.) / 2.))
                            .left(relative(shown))
                            .ml(px(-6.))
                            .size(px(12.))
                            .child(
                                div()
                                    .size_full()
                                    .rounded_full()
                                    .bg(theme.thumb)
                                    .shadow(theme.shadow_thumb())
                                    .opacity(if seeking { 1. } else { 0. })
                                    .group_hover(SEEK_GROUP, |style| style.opacity(1.)),
                            ),
                    ),
            );

        let mut like = IconButton::new(
            "like",
            if self.liked {
                IconName::HeartFilled
            } else {
                IconName::Heart
            },
        )
        .size(px(26.))
        .icon_size(px(15.))
        .tooltip(if self.liked { "取消喜欢" } else { "喜欢" });
        if self.liked {
            like = like.color(theme.accent);
        }

        let now_playing = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(Cover::new(self.cover, px(48.)))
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
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(self.title.clone()),
                            )
                            .children(
                                self.quality
                                    .map(|quality| Badge::new(quality).tone(BadgeTone::Gold)),
                            )
                            .child(with_handler(like, self.on_like)),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(theme.text_small)
                            .text_color(theme.text_secondary)
                            .child(self.artists.clone()),
                    ),
            );

        let mut shuffle = IconButton::new("shuffle", IconName::Shuffle)
            .icon_size(px(15.))
            .tooltip(if self.shuffle {
                "关闭随机播放"
            } else {
                "随机播放"
            });
        if self.shuffle {
            shuffle = shuffle.color(theme.accent);
        }
        let mut repeat = IconButton::new(
            "repeat",
            if self.repeat == Repeat::One {
                IconName::RepeatOne
            } else {
                IconName::Repeat
            },
        )
        .icon_size(px(15.))
        .tooltip(match self.repeat {
            Repeat::Off => "循环播放",
            Repeat::All => "列表循环",
            Repeat::One => "单曲循环",
        });
        if self.repeat != Repeat::Off {
            repeat = repeat.color(theme.accent);
        }
        let play_pause = IconButton::new(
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
        .tooltip(if self.playing { "暂停" } else { "播放" });
        let skip = |id: &'static str, icon: IconName, tooltip: &'static str| {
            IconButton::new(id, icon)
                .icon_size(px(17.))
                .color(theme.text)
                .tooltip(tooltip)
        };
        let transport = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(with_handler(shuffle, self.on_shuffle))
            .child(with_handler(
                skip("previous", IconName::SkipBackFilled, "上一首"),
                self.on_previous,
            ))
            .child(with_handler(play_pause, self.on_play_pause))
            .child(with_handler(
                skip("next", IconName::SkipForwardFilled, "下一首"),
                self.on_next,
            ))
            .child(with_handler(repeat, self.on_repeat));

        let tools = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(2.))
            .child(
                div()
                    .flex_none()
                    .mr(px(8.))
                    .text_size(theme.text_small)
                    .text_color(theme.text_secondary)
                    .child(format!("{} / {}", self.elapsed, self.duration)),
            )
            .children(self.tools);

        let bar = div()
            .id(self.id)
            .relative()
            .flex_none()
            .w_full()
            .h(px(72.))
            .px(px(20.))
            .flex()
            .items_center()
            .gap(px(16.))
            .bg(theme.raised)
            .text_size(theme.text_body)
            .text_color(theme.text)
            .child(now_playing)
            .child(transport)
            .child(tools)
            // Last, so it is above the controls where they overlap its hit area.
            .child(seek_line);

        let (playing, liked, title) = (self.playing, self.liked, self.title);
        self.usage
            .props(|| format!("playing={playing} liked={liked} position={position:.2}"))
            .text(|| title)
            .tag(bar)
    }
}
