use gpui::{
    App, ClickEvent, ElementId, FontWeight, IntoElement, RenderOnce, SharedString, Window, div,
    prelude::*, px, relative,
};
use gpui_base::spring;

use crate::{
    ActiveTheme, Badge, BadgeTone, ButtonVariant, ComponentMeta, ComponentUse, Cover, IconButton,
    IconName, component_meta, motion,
};

static META: ComponentMeta = component_meta!("PlayerBar");

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// The bar that floats over the bottom of the window: what is playing, the
/// transport controls, and where playback is.
#[derive(IntoElement)]
pub struct PlayerBar {
    id: ElementId,
    cover: u64,
    title: SharedString,
    artists: SharedString,
    quality: Option<SharedString>,
    playing: bool,
    liked: bool,
    progress: f32,
    elapsed: SharedString,
    duration: SharedString,
    on_play_pause: Option<ClickHandler>,
    on_like: Option<ClickHandler>,
    on_previous: Option<ClickHandler>,
    on_next: Option<ClickHandler>,
    usage: ComponentUse,
}

impl PlayerBar {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            cover: 0,
            title: SharedString::default(),
            artists: SharedString::default(),
            quality: None,
            playing: false,
            liked: false,
            progress: 0.,
            elapsed: SharedString::default(),
            duration: SharedString::default(),
            on_play_pause: None,
            on_like: None,
            on_previous: None,
            on_next: None,
            usage: ComponentUse::new(&META),
        }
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

    /// Position in the track, from 0 to 1, with both times already formatted.
    pub fn position(
        mut self,
        progress: f32,
        elapsed: impl Into<SharedString>,
        duration: impl Into<SharedString>,
    ) -> Self {
        self.progress = progress.clamp(0., 1.);
        self.elapsed = elapsed.into();
        self.duration = duration.into();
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
}

impl RenderOnce for PlayerBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // The line follows changes of position instead of jumping.
        let progress = spring(
            (self.id.clone(), "progress"),
            self.progress,
            motion::quick(),
            window,
            cx,
        );
        let theme = cx.theme();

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
        if let Some(on_like) = self.on_like {
            like = like.on_click(on_like);
        }

        let mut play_pause = IconButton::new(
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
        if let Some(on_play_pause) = self.on_play_pause {
            play_pause = play_pause.on_click(on_play_pause);
        }

        let now_playing = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(Cover::new(self.cover, px(44.)).radius(px(22.)))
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
                            .child(like),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(theme.text_small)
                            .text_color(theme.text_secondary)
                            .child(self.artists.clone()),
                    ),
            );

        let mut previous = IconButton::new("previous", IconName::SkipBackFilled)
            .icon_size(px(17.))
            .color(theme.text)
            .tooltip("上一首");
        if let Some(on_previous) = self.on_previous {
            previous = previous.on_click(on_previous);
        }
        let mut next = IconButton::new("next", IconName::SkipForwardFilled)
            .icon_size(px(17.))
            .color(theme.text)
            .tooltip("下一首");
        if let Some(on_next) = self.on_next {
            next = next.on_click(on_next);
        }
        let transport = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                IconButton::new("shuffle", IconName::Shuffle)
                    .icon_size(px(15.))
                    .tooltip("随机播放"),
            )
            .child(previous)
            .child(play_pause)
            .child(next)
            .child(
                IconButton::new("repeat", IconName::Repeat)
                    .icon_size(px(15.))
                    .tooltip("循环"),
            );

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
            .child(
                IconButton::new("volume", IconName::Volume2)
                    .icon_size(px(16.))
                    .tooltip("音量"),
            )
            .child(
                IconButton::new("queue", IconName::ListMusic)
                    .icon_size(px(16.))
                    .tooltip("播放队列"),
            )
            .child(
                IconButton::new("expand", IconName::ChevronUp)
                    .icon_size(px(17.))
                    .tooltip("展开播放页"),
            );

        let bar = div()
            .id(self.id)
            // It floats over the page: what is under it must not react.
            .occlude()
            .relative()
            .w_full()
            .max_w(px(920.))
            .h(px(64.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(16.))
            .rounded_full()
            .bg(theme.floating)
            .border_1()
            .border_color(theme.border_strong)
            .shadow(theme.shadow_floating())
            .text_size(theme.text_body)
            .text_color(theme.text)
            // The progress line runs along the straight part of the top edge.
            .child(
                div()
                    .absolute()
                    .top(px(-1.))
                    .left(px(32.))
                    .right(px(32.))
                    .h(px(2.))
                    .child(
                        div()
                            .h_full()
                            .w(relative(progress))
                            .rounded_full()
                            .bg(theme.accent)
                            .shadow(theme.glow()),
                    ),
            )
            .child(now_playing)
            .child(transport)
            .child(tools);

        let (playing, liked, title) = (self.playing, self.liked, self.title);
        let fraction = self.progress;
        self.usage
            .props(|| format!("playing={playing} liked={liked} progress={fraction:.2}"))
            .text(|| title)
            .tag(bar)
    }
}
