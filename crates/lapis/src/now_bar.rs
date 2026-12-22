use std::sync::Arc;

use gpui::{
    App, Context, Entity, IntoElement, Render, SharedString, Subscription, Window, div, prelude::*,
    px,
};
use lapis_model::{PlayMode, Quality, Song};
use lapis_ui::format;
use lapis_ui::{
    ActiveTheme, Cover, FloatRegion, IconButton, IconName, Menu, MenuItem, ModeButton, MorphStyle,
    NowPlaying, PlayerBar, Popover, QualityMark, SliderState, VolumeButton,
};

use crate::artwork;
use crate::player::{MODES, Player, QUALITIES};
use crate::services::services;
use crate::song_list::{artists, like};

/// Songs the queue's panel shows.
const UPCOMING: usize = 40;
const ROW: f32 = 48.;

/// How the button of the play modes changes its icon.
pub struct ModeMotion(pub MorphStyle);

impl gpui::Global for ModeMotion {}

/// The player bar: what [`Player`] is doing, and the controls for it.
pub struct NowBar {
    /// From 0 to 100. Nothing listens to it before there is sound.
    volume: Entity<SliderState>,
    muted: bool,
    /// The whole bar: what opens from it opens above it.
    region: FloatRegion,
    _watching: [Subscription; 3],
}

fn mode_icon(mode: PlayMode) -> IconName {
    match mode {
        PlayMode::Sequence => IconName::ListOrdered,
        PlayMode::LoopAll => IconName::Repeat,
        PlayMode::LoopOne => IconName::RepeatOne,
        PlayMode::Shuffle => IconName::Shuffle,
        PlayMode::Heartbeat => IconName::HeartPulse,
    }
}

fn mode_name(mode: PlayMode) -> &'static str {
    match mode {
        PlayMode::Sequence => "顺序播放",
        PlayMode::LoopAll => "列表循环",
        PlayMode::LoopOne => "单曲循环",
        PlayMode::Shuffle => "随机播放",
        PlayMode::Heartbeat => "心动模式",
    }
}

fn quality_name(quality: Quality) -> &'static str {
    match quality {
        Quality::Standard => "标准",
        Quality::Higher => "较高",
        Quality::ExHigh => "极高",
        Quality::Lossless => "无损",
        Quality::HiRes => "Hi-Res",
        Quality::Dolby => "杜比全景声",
        Quality::JyEffect => "高清环绕声",
        Quality::JyMaster => "超清母带",
        Quality::Sky => "沉浸环绕声",
        Quality::Vivid => "臻音全景声",
    }
}

impl NowBar {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let volume = cx.new(|_| SliderState::new().min(0.).max(100.).default_value(70.));
        let (player, library) = {
            let services = services(cx);
            (services.player.clone(), services.library.clone())
        };
        Self {
            _watching: [
                cx.observe(&player, |_, _, cx| cx.notify()),
                cx.observe(&library, |_, _, cx| cx.notify()),
                cx.observe(&volume, |_, _, cx| cx.notify()),
            ],
            volume,
            muted: false,
            region: FloatRegion::new(),
        }
    }

    fn now(&self, window: &mut Window, cx: &mut App) -> Option<NowPlaying> {
        let player = services(cx).player.read(cx);
        let song = player.song()?.clone();
        let (position, quality) = (player.position(), player.quality());
        // No song sounds better than the catalogue has it.
        let quality = song.access.best.map_or(quality, |best| best.min(quality));
        let liked = services(cx).library.read(cx).is_liked(song.id);
        let cover = artwork::cover(&song.album.artwork, song.album.id.0, px(48.), window, cx);
        Some(NowPlaying {
            cover,
            title: song.title.clone().into(),
            artists: artists(&song),
            liked,
            position,
            length: song.duration,
            quality: Some(QualityMark::new(
                quality_name(quality),
                quality >= Quality::Lossless,
                |_, cx| quality_menu(cx),
            )),
        })
    }

    fn volume_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (asked, changed) = (cx.entity(), cx.entity().downgrade());
        // Read straight from here: the entity cannot be read while it draws.
        let muted = self.muted;
        VolumeButton::new(
            "volume",
            &self.volume,
            &self.region,
            muted,
            move |cx| asked.read(cx).muted,
            move |muted, _, cx| {
                let _ = changed.update(cx, |this, cx| {
                    if this.muted != muted {
                        this.muted = muted;
                        cx.notify();
                    }
                });
            },
        )
    }

    fn queue_button(&self) -> impl IntoElement + use<> {
        Popover::new(
            "queue",
            IconButton::new("queue-button", IconName::ListMusic)
                .icon_size(px(16.))
                .tooltip("播放队列"),
            |_, window, cx| queue(window, cx),
        )
        .over(&self.region)
    }
}

fn with_player(cx: &mut App, act: impl FnOnce(&mut Player, &mut Context<Player>)) {
    let player = services(cx).player.clone();
    player.update(cx, act);
}

fn quality_menu(cx: &App) -> Menu {
    let chosen = services(cx).player.read(cx).quality();
    QUALITIES
        .into_iter()
        .fold(Menu::new().label("播放音质"), |menu, quality| {
            menu.item(
                MenuItem::new(quality_name(quality))
                    .chosen(quality == chosen)
                    .on_select(move |_, cx| {
                        with_player(cx, |player, cx| player.set_quality(quality, cx));
                    }),
            )
        })
}

fn mode_menu(cx: &App) -> Menu {
    let chosen = services(cx).player.read(cx).mode();
    MODES.into_iter().fold(Menu::new(), |menu, mode| {
        menu.item(
            MenuItem::new(mode_name(mode))
                .icon(mode_icon(mode))
                .chosen(mode == chosen)
                .on_select(move |_, cx| with_player(cx, |player, cx| player.set_mode(mode, cx))),
        )
    })
}

/// What comes next, in a panel over the bar.
fn queue(window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
    let services = services(cx);
    let next = services.player.read(cx).upcoming();
    let count = next.len();
    let ids: Vec<_> = next.iter().take(UPCOMING).copied().collect();
    let songs = services.songs.clone();
    songs.update(cx, |songs, cx| songs.want(ids.iter().copied(), cx));
    let known: Vec<_> = ids
        .into_iter()
        .map(|id| (id, songs.read(cx).song(id).cloned()))
        .collect();
    let rows: Vec<_> = known
        .into_iter()
        .map(|(id, song)| {
            let row = song.map(|song| queued(&song, window, cx));
            let hover = cx.theme().hover;
            div()
                .id(("queued", id.0))
                .flex_none()
                .h(px(ROW))
                .px(px(8.))
                .flex()
                .items_center()
                .rounded(cx.theme().radius_md)
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .on_click(move |_, _, cx| {
                    with_player(cx, |player, cx| player.skip_to(id, cx));
                })
                .children(row)
        })
        .collect();
    let theme = cx.theme();
    let more = count.saturating_sub(UPCOMING);
    let quiet = |text: String| {
        div()
            .flex_none()
            .px(px(8.))
            .h(px(30.))
            .flex()
            .items_center()
            .text_size(theme.text_small)
            .text_color(theme.text_on_glass)
            .child(text)
    };
    div()
        .id("queue-panel")
        .w(px(300.))
        .max_h(px(384.))
        .overflow_y_scroll()
        .p(px(6.))
        .flex()
        .flex_col()
        .child(quiet(if count == 0 {
            "后面没有歌了".to_owned()
        } else {
            format!("接下来播放 {} 首", format::thousands(count))
        }))
        .children(rows)
        .when(more > 0, |panel| {
            panel.child(quiet(format!("还有 {} 首", format::thousands(more))))
        })
}

fn queued(song: &Arc<Song>, window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
    let cover = artwork::cover(&song.album.artwork, song.album.id.0, px(34.), window, cx);
    let theme = cx.theme();
    div()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(10.))
        .child(Cover::new(cover, px(34.)))
        .child(
            div()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .truncate()
                        .child(SharedString::from(song.title.clone())),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(theme.text_small)
                        .text_color(theme.text_on_glass)
                        .child(artists(song)),
                ),
        )
}

impl Render for NowBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = self.now(window, cx);
        let volume = self.volume_button(cx);
        let player = services(cx).player.read(cx);
        let (playing, mode) = (player.is_playing(), player.mode());
        let heart = player.song().map(|song| song.id).zip(now.as_ref());
        let heart = heart.map(|(id, now)| (id, now.liked));
        let style = cx
            .try_global::<ModeMotion>()
            .map_or(MorphStyle::default(), |it| it.0);
        let mode = ModeButton::new(
            "mode",
            mode_icon(mode),
            mode_name(mode),
            |_, cx| mode_menu(cx),
            move |_, cx| {
                let at = MODES.iter().position(|&other| other == mode).unwrap_or(0);
                let next = MODES[(at + 1) % MODES.len()];
                with_player(cx, |player, cx| player.set_mode(next, cx));
                mode_name(next).into()
            },
        )
        .style(style)
        .over(&self.region);
        let bar = PlayerBar::new("player-bar", &self.region)
            .now(now)
            .playing(playing)
            .mode(mode)
            .volume(volume)
            .tool(self.queue_button())
            .on_play_pause(|_, _, cx| with_player(cx, Player::toggle))
            .on_previous(|_, _, cx| with_player(cx, |player, cx| player.skip(-1, cx)))
            .on_next(|_, _, cx| with_player(cx, |player, cx| player.skip(1, cx)))
            .on_seek(|to, _, cx| with_player(cx, |player, cx| player.seek(to, cx)));
        match heart {
            Some((id, liked)) => bar.on_like(move |_, _, cx| like(id, !liked, cx)),
            None => bar,
        }
    }
}
