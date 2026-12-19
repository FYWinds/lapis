use std::ops::Range;

use gpui::{
    Context, IntoElement, Render, UniformListScrollHandle, Window, div, prelude::*, px,
    uniform_list,
};
use gpui_base::Scrollbar;
use lapis_ui::{ActiveTheme, ComponentMeta, ComponentUse, TrackRow, component_meta};

use crate::fixtures::{self, Playlist};

static META: ComponentMeta = component_meta!("PlaylistPage");
static HEADER: ComponentMeta = component_meta!("PlaylistHeader");

/// A playlist: what it is, then its tracks.
pub struct PlaylistPage {
    playlist: Playlist,
    selected: Option<usize>,
    scroll: UniformListScrollHandle,
}

impl PlaylistPage {
    pub fn new() -> Self {
        Self {
            playlist: fixtures::playlist(),
            selected: None,
            scroll: UniformListScrollHandle::new(),
        }
    }
}

impl Render for PlaylistPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let total: u32 = self.playlist.tracks.iter().map(|track| track.seconds).sum();

        let header = div()
            .flex_none()
            .flex()
            .gap_5()
            .p_6()
            .child(
                div()
                    .flex_none()
                    .size(px(144.))
                    .rounded(theme.radius_medium)
                    .bg(theme.surface_active),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .justify_end()
                    .gap_2()
                    .child(
                        div()
                            .text_size(theme.text_small)
                            .text_color(theme.text_muted)
                            .child("歌单"),
                    )
                    .child(
                        div()
                            .text_size(theme.text_title)
                            .child(self.playlist.title.clone()),
                    )
                    .child(
                        div()
                            .text_color(theme.text_muted)
                            .child(self.playlist.description.clone()),
                    )
                    .child(
                        div()
                            .text_size(theme.text_small)
                            .text_color(theme.text_muted)
                            .child(format!(
                                "{} 首 · {} 小时 {} 分钟",
                                self.playlist.tracks.len(),
                                total / 3600,
                                total % 3600 / 60
                            )),
                    ),
            );

        let rows = uniform_list(
            "tracks",
            self.playlist.tracks.len(),
            cx.processor(|this, range: Range<usize>, _, cx| {
                range
                    .map(|index| {
                        let track = &this.playlist.tracks[index];
                        TrackRow::new(index, index)
                            .title(track.title.clone())
                            .artists(track.artists.clone())
                            .album(track.album.clone())
                            .duration(track.duration.clone())
                            .selected(this.selected == Some(index))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.selected = Some(index);
                                cx.notify();
                            }))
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
            .child(ComponentUse::new(&HEADER).tag(header))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .px_3()
                    .child(rows)
                    .child(Scrollbar::vertical(&self.scroll)),
            );
        ComponentUse::new(&META).tag(page)
    }
}
