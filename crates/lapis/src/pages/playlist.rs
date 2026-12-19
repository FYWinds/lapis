use std::ops::Range;

use gpui::{
    AnyElement, Context, Entity, FontWeight, IntoElement, Render, UniformListScrollHandle, Window,
    div, prelude::*, px, uniform_list,
};
use gpui_base::Scrollbar;
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, ComponentMeta, ComponentUse, Cover, IconButton, IconName,
    TrackRow, component_meta,
};

use crate::fixtures::{self, Playlist};
use crate::player::FakePlayer;
use crate::shell::PLAYER_BAR_CLEARANCE;

static META: ComponentMeta = component_meta!("PlaylistPage");
static HEADER: ComponentMeta = component_meta!("PlaylistHeader");

/// A playlist: what it is, then its tracks.
pub struct PlaylistPage {
    playlist: usize,
    player: Entity<FakePlayer>,
    selected: Option<usize>,
    scroll: UniformListScrollHandle,
}

impl PlaylistPage {
    pub fn new(player: Entity<FakePlayer>, cx: &mut Context<Self>) -> Self {
        // The row of the track being played is marked.
        cx.observe(&player, |_, _, cx| cx.notify()).detach();
        Self {
            playlist: 0,
            player,
            selected: None,
            scroll: UniformListScrollHandle::new(),
        }
    }

    /// Shows the playlist at `index`, from its top.
    pub fn open(&mut self, index: usize, cx: &mut Context<Self>) {
        if index != self.playlist {
            self.playlist = index;
            self.selected = None;
            self.scroll = UniformListScrollHandle::new();
        }
        cx.notify();
    }

    fn data(&self) -> &'static Playlist {
        &fixtures::playlists()[self.playlist]
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let playlist = self.data();
        let total: u32 = playlist.tracks.iter().map(|track| track.seconds).sum();
        let length = match (total / 3600, total % 3600 / 60) {
            (0, minutes) => format!("{minutes} 分钟"),
            (hours, minutes) => format!("{hours} 小时 {minutes} 分钟"),
        };
        let index = self.playlist;

        let actions = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .pt(px(8.))
            .child(
                Button::new("play-all", "播放全部")
                    .icon(IconName::PlayFilled)
                    .variant(ButtonVariant::Primary)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.player
                            .update(cx, |player, cx| player.play(index, 0, cx));
                    })),
            )
            .child(Button::new("shuffle-all", "随机播放").icon(IconName::Shuffle))
            .child(IconButton::new("like-playlist", IconName::Heart).tooltip("收藏"))
            .child(IconButton::new("download-playlist", IconName::Download).tooltip("下载"))
            .child(IconButton::new("more", IconName::Ellipsis).tooltip("更多"));

        let header = div()
            .flex_none()
            .flex()
            .items_end()
            .gap(px(24.))
            .px(px(28.))
            .pt(px(8.))
            .pb(px(20.))
            .child(
                div()
                    .flex_none()
                    .rounded(theme.radius_lg)
                    .shadow(theme.shadow_floating())
                    .child(Cover::new(playlist.cover, px(176.)).radius(theme.radius_lg)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(theme.text_small)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.accent)
                            .child("歌单"),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(theme.text_display)
                            .font_weight(FontWeight::BOLD)
                            .child(playlist.title.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_color(theme.text_secondary)
                            .child(playlist.description.clone()),
                    )
                    .child(
                        div()
                            .text_size(theme.text_small)
                            .text_color(theme.text_tertiary)
                            .child(format!("{} 首 · {length}", playlist.tracks.len())),
                    )
                    .child(actions),
            );
        ComponentUse::new(&HEADER).tag(header)
    }
}

impl Render for PlaylistPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.data().tracks.len();
        // Empty rows at the end keep the last tracks clear of the player bar.
        let clearance = (PLAYER_BAR_CLEARANCE / f32::from(TrackRow::height(cx))).ceil() as usize;

        let rows = uniform_list(
            "tracks",
            count + clearance,
            cx.processor(move |this, range: Range<usize>, _, cx| {
                let height = TrackRow::height(cx);
                let (playlist, player) = (this.playlist, this.player.read(cx));
                let playing = (player.playlist == playlist).then_some(player.track);
                range
                    .map(|index| -> AnyElement {
                        let Some(track) = this.data().tracks.get(index) else {
                            return div().h(height).into_any_element();
                        };
                        TrackRow::new(index, index)
                            .cover(track.cover)
                            .title(track.title.clone())
                            .artists(track.artists.clone())
                            .album(track.album.clone())
                            .duration(track.duration.clone())
                            .selected(this.selected == Some(index))
                            .playing(playing == Some(index))
                            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                                this.selected = Some(index);
                                if event.click_count() >= 2 {
                                    this.player
                                        .update(cx, |player, cx| player.play(playlist, index, cx));
                                }
                                cx.notify();
                            }))
                            .into_any_element()
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .h_full();

        let page = div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.header(cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .px(px(20.))
                    .child(rows)
                    .child(Scrollbar::vertical(&self.scroll)),
            );
        ComponentUse::new(&META).tag(page)
    }
}
