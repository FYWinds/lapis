use std::collections::HashSet;
use std::ops::Range;

use gpui::{
    ClipboardItem, Context, Entity, FontWeight, IntoElement, Render, UniformListScrollHandle,
    Window, div, prelude::*, px, uniform_list,
};
use gpui_base::Scrollbar;
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, ComponentMeta, ComponentUse, ContextMenu, Cover,
    DropdownMenu, IconButton, IconName, Menu, MenuItem, Toast, ToastTone, TrackRow, component_meta,
    toast,
};

use crate::fixtures::{self, Playlist};
use crate::player::FakePlayer;

static META: ComponentMeta = component_meta!("PlaylistPage");
static HEADER: ComponentMeta = component_meta!("PlaylistHeader");

/// A playlist: what it is, then its tracks.
pub struct PlaylistPage {
    playlist: usize,
    player: Entity<FakePlayer>,
    selected: Option<usize>,
    /// The playlists the user marked as collected, for as long as the window lives.
    collected: HashSet<usize>,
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
            collected: HashSet::new(),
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
        let collected = self.collected.contains(&index);

        let mut collect = IconButton::new(
            "collect",
            if collected {
                IconName::HeartFilled
            } else {
                IconName::Heart
            },
        )
        .tooltip(if collected { "取消收藏" } else { "收藏" })
        .on_click(cx.listener(move |this, _, _, cx| {
            let message = if this.collected.remove(&index) {
                Toast::new("已取消收藏")
            } else {
                this.collected.insert(index);
                Toast::new("已收藏").tone(ToastTone::Success)
            };
            toast(cx, message.description(this.data().title.clone()));
            cx.notify();
        }));
        if collected {
            collect = collect.color(theme.accent);
        }

        let player = self.player.downgrade();
        let more =
            DropdownMenu::new(
                "more",
                IconButton::new("more-button", IconName::Ellipsis).tooltip("更多"),
                move |_, _| {
                    let player = player.clone();
                    let title = playlist.title.clone();
                    Menu::new()
                        .item(MenuItem::new("播放全部").icon(IconName::Play).on_select(
                            move |_, cx| {
                                let _ = player.update(cx, |player, cx| player.play(index, 0, cx));
                            },
                        ))
                        .separator()
                        .item(MenuItem::new("复制歌单名").icon(IconName::Copy).on_select(
                            move |_, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(title.to_string()));
                                toast(cx, Toast::new("已复制歌单名"));
                            },
                        ))
                },
            );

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
            .child(
                Button::new("shuffle-all", "随机播放")
                    .icon(IconName::Shuffle)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.player
                            .update(cx, |player, cx| player.play_shuffled(index, cx));
                    })),
            )
            .child(collect)
            .child(more);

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
        let rows = uniform_list(
            "tracks",
            self.data().tracks.len(),
            cx.processor(move |this, range: Range<usize>, _, cx| {
                let (playlist, player) = (this.playlist, this.player.read(cx));
                let playing = (player.playlist == playlist).then_some(player.track);
                range
                    .map(|index| {
                        let track = &this.data().tracks[index];
                        let menu_open = ContextMenu::is_open(("track-menu", index), cx);
                        let row = TrackRow::new(index, index)
                            .cover(track.cover)
                            .title(track.title.clone())
                            .artists(track.artists.clone())
                            .album(track.album.clone())
                            .duration(track.duration.clone())
                            // The row its menu belongs to looks held.
                            .selected(this.selected == Some(index) || menu_open)
                            .playing(playing == Some(index))
                            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                                this.selected = Some(index);
                                if event.click_count() >= 2 {
                                    this.player
                                        .update(cx, |player, cx| player.play(playlist, index, cx));
                                }
                                cx.notify();
                            }));
                        let player = this.player.downgrade();
                        ContextMenu::new(("track-menu", index), row, move |_, _| {
                            let (play, queue) = (player.clone(), player.clone());
                            Menu::new()
                                .item(MenuItem::new("播放").icon(IconName::Play).on_select(
                                    move |_, cx| {
                                        let _ = play.update(cx, |player, cx| {
                                            player.play(playlist, index, cx);
                                        });
                                    },
                                ))
                                .item(
                                    MenuItem::new("下一首播放")
                                        .icon(IconName::ListStart)
                                        .on_select(move |_, cx| {
                                            let _ = queue.update(cx, |player, cx| {
                                                player.queue_next(playlist, index, cx);
                                            });
                                            toast(
                                                cx,
                                                Toast::new("下一首播放")
                                                    .icon(IconName::ListStart)
                                                    .description(track.title.clone()),
                                            );
                                        }),
                                )
                                .separator()
                                .item(
                                    MenuItem::new("复制歌名和歌手")
                                        .icon(IconName::Copy)
                                        .on_select(move |_, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                format!("{} - {}", track.title, track.artists),
                                            ));
                                            toast(cx, Toast::new("已复制"));
                                        }),
                                )
                        })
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
