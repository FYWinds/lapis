//! Gallery cards for the dialog, toasts and the skeleton.

use std::rc::Rc;

use gpui::{
    App, ClickEvent, Context, FontWeight, IntoElement, Pixels, Render, SharedString, Window, div,
    prelude::*, px, relative,
};
use lapis_experiments::registry::TrackRowDensity;
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, ConfirmDialog, Cover, Dialog, ExperimentsExt, IconName,
    Skeleton, Toast, ToastTone, Toggle, TrackRow, toast,
};

use super::{card, row};

/// Invented tracks the skeleton rows stand in for: title, artists, album,
/// duration.
const TRACKS: [(&str, &str, &str, &str); 4] = [
    ("雨后的旧唱片机", "苏木 / 北岛电台", "城市边缘", "3:41"),
    ("Neon Ferry", "Lumen Coast", "Harbor Lights", "4:05"),
    ("纸飞机与晚霞", "七号公园", "夏日剪影（加长版）", "2:52"),
    ("Quiet Orbit", "Astra Vale / 林间", "Satellites", "5:18"),
];

/// Widths of the skeleton bars of each row, so the rows do not look stamped:
/// title and artists as a share of the heading, album in pixels.
const BARS: [(f32, f32, f32); 4] = [
    (0.46, 0.28, 120.),
    (0.34, 0.22, 150.),
    (0.52, 0.31, 96.),
    (0.40, 0.25, 136.),
];

pub struct FeedbackDemo {
    editing: bool,
    /// Whether a press on the scrim closes the edit dialog.
    dismissible: bool,
    public: bool,
    comments: bool,
    clearing: bool,
    deleting: bool,
    /// What the last dialog ended with.
    outcome: SharedString,
    undone: usize,
    loading: bool,
}

impl FeedbackDemo {
    pub fn new(_window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self {
            editing: false,
            dismissible: true,
            public: true,
            comments: false,
            clearing: false,
            deleting: false,
            outcome: "还没有打开过".into(),
            undone: 0,
            loading: true,
        }
    }

    /// A handler for components that report with neither event nor value.
    fn handler(
        cx: &Context<Self>,
        change: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> impl Fn(&mut Window, &mut App) + 'static {
        let this = cx.entity().downgrade();
        move |_, cx| {
            let _ = this.update(cx, |this, cx| {
                change(this, cx);
                cx.notify();
            });
        }
    }

    /// A click handler that changes the demo and redraws it.
    fn click(
        cx: &Context<Self>,
        change: impl Fn(&mut Self) + 'static,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |this, _: &ClickEvent, _, cx| {
            change(this);
            cx.notify();
        })
    }

    fn toggle(
        cx: &Context<Self>,
        set: impl Fn(&mut Self, bool) + 'static,
    ) -> impl Fn(bool, &mut Window, &mut App) + 'static {
        let this = cx.entity().downgrade();
        move |next, _, cx| {
            let _ = this.update(cx, |this, cx| {
                set(this, next);
                cx.notify();
            });
        }
    }

    fn dialogs(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let setting = |label: &'static str, note: &'static str, control: Toggle| {
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(div().font_weight(FontWeight::MEDIUM).child(label))
                        .child(
                            div()
                                .text_size(theme.text_small)
                                .text_color(theme.text_secondary)
                                .child(note),
                        ),
                )
                .child(control)
        };

        let edit = Dialog::new("edit-playlist", self.editing)
            .title("编辑歌单信息")
            .description("修改会同步到你登录的所有设备。")
            .dismissible(self.dismissible)
            .on_close(Self::handler(cx, |this, _| {
                this.editing = false;
                this.outcome = "编辑：关闭，未保存".into();
            }))
            .child(setting(
                "公开歌单",
                "所有人都能在你的主页看到它",
                Toggle::new("edit-public", self.public)
                    .on_change(Self::toggle(cx, |this, next| this.public = next)),
            ))
            .child(setting(
                "允许评论",
                "听众可以在歌单下留言",
                Toggle::new("edit-comments", self.comments)
                    .on_change(Self::toggle(cx, |this, next| this.comments = next)),
            ))
            .button(
                Button::new("edit-cancel", "取消").on_click(Self::click(cx, |this| {
                    this.editing = false;
                    this.outcome = "编辑：取消".into();
                })),
            )
            .button(
                Button::new("edit-save", "保存")
                    .variant(ButtonVariant::Primary)
                    .on_click(Self::click(cx, |this| {
                        this.editing = false;
                        this.outcome = format!(
                            "编辑：已保存（{}，{}评论）",
                            if this.public { "公开" } else { "私密" },
                            if this.comments { "允许" } else { "不允许" },
                        )
                        .into();
                    })),
            );

        let clear = ConfirmDialog::new("clear-queue", self.clearing)
            .title("清空播放队列？")
            .description("队列里的 32 首歌会被移除，正在播放的这首不受影响。")
            .confirm_label("清空")
            .on_confirm(Self::handler(cx, |this, _| {
                this.clearing = false;
                this.outcome = "确认：已清空播放队列".into();
            }))
            .on_close(Self::handler(cx, |this, _| {
                // Still open means it closed without confirming.
                if this.clearing {
                    this.clearing = false;
                    this.outcome = "确认：取消".into();
                }
            }));

        let delete = ConfirmDialog::new("delete-playlist", self.deleting)
            .title("删除歌单")
            .description(
                "「深夜写代码」会被永久删除，收藏它的 1,204 位听众也将无法再打开。其中的 48 首歌仍留在你的曲库里。",
            )
            .confirm_label("删除")
            .cancel_label("保留")
            .danger(true)
            .on_confirm(Self::handler(cx, |this, cx| {
                this.deleting = false;
                this.outcome = "删除：已删除歌单".into();
                let undo = Self::handler(cx, |this, _| this.outcome = "删除：已撤销".into());
                toast(
                    cx,
                    Toast::new("歌单已删除")
                        .description("深夜写代码")
                        .tone(ToastTone::Success)
                        .action("撤销", undo),
                );
            }))
            .on_close(Self::handler(cx, |this, _| {
                if this.deleting {
                    this.deleting = false;
                    this.outcome = "删除：保留".into();
                }
            }));

        card(
            "Dialog",
            "Esc 或点遮罩关闭，Tab 只在对话框里转；危险操作回车不确认",
            cx,
        )
        .child(
            row()
                .child(
                    Button::new("open-edit", "编辑歌单信息")
                        .on_click(Self::click(cx, |this| this.editing = true)),
                )
                .child(
                    Button::new("open-clear", "清空播放队列")
                        .on_click(Self::click(cx, |this| this.clearing = true)),
                )
                .child(
                    Button::new("open-delete", "删除歌单")
                        .on_click(Self::click(cx, |this| this.deleting = true)),
                ),
        )
        .child(
            row()
                .child(
                    Toggle::new("edit-dismissible", self.dismissible)
                        .on_change(Self::toggle(cx, |this, next| this.dismissible = next)),
                )
                .child(
                    div()
                        .text_color(cx.theme().text_secondary)
                        .child("编辑对话框可以点遮罩关闭"),
                ),
        )
        .child(
            div()
                .text_color(cx.theme().text_secondary)
                .child(format!("结果：{}", self.outcome)),
        )
        .child(edit)
        .child(clear)
        .child(delete)
    }

    fn toasts(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let undo = Rc::new(Self::handler(cx, |this, _| this.undone += 1));
        card(
            "Toast",
            "4 秒后自己消失，悬停时暂停；最多同时三条",
            cx,
        )
        .child(
            row()
                .child(Button::new("toast-plain", "普通").on_click(|_, _, cx| {
                    toast(
                        cx,
                        Toast::new("已添加到播放队列").icon(IconName::ListMusic),
                    )
                }))
                .child(Button::new("toast-success", "成功").on_click(|_, _, cx| {
                    toast(
                        cx,
                        Toast::new("下载完成")
                            .description("雨后的旧唱片机 · 苏木")
                            .tone(ToastTone::Success),
                    )
                }))
                .child(Button::new("toast-error", "失败").on_click(|_, _, cx| {
                    toast(
                        cx,
                        Toast::new("无法播放这首歌")
                            .description("网络连接已断开，恢复后会自动重试")
                            .tone(ToastTone::Error),
                    )
                }))
                .child(
                    Button::new("toast-action", "带操作").on_click(move |_, _, cx| {
                        let undo = undo.clone();
                        toast(
                            cx,
                            Toast::new("已从歌单移除")
                                .description("Neon Ferry")
                                .icon(IconName::ListMusic)
                                .action("撤销", move |window, cx| undo(window, cx)),
                        )
                    }),
                )
                .child(Button::new("toast-long", "长文本").on_click(|_, _, cx| {
                    toast(
                        cx,
                        Toast::new("歌单「凌晨四点的便利店与一整夜没停的雨」已经同步到你所有的设备上")
                            .description(
                                "其中 3 首歌在当前地区暂时无法播放，它们会以灰色显示，等可以播放时会自动恢复。",
                            )
                            .icon(IconName::Download),
                    )
                }))
                .child(Button::new("toast-burst", "连续四条").on_click(|_, _, cx| {
                    for (index, (title, ..)) in TRACKS.iter().enumerate() {
                        toast(
                            cx,
                            Toast::new(format!("第 {} 首已加入队列", index + 1))
                                .description(*title)
                                .icon(IconName::ListMusic),
                        );
                    }
                })),
        )
        .child(
            div()
                .text_color(cx.theme().text_secondary)
                .child(format!("撤销了 {} 次", self.undone)),
        )
    }

    fn skeletons(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let loading = self.loading;
        let rows: Vec<_> = TRACKS
            .iter()
            .zip(BARS)
            .enumerate()
            .map(|(index, (&(title, artists, album, duration), bars))| {
                if loading {
                    skeleton_row(bars, cx).into_any_element()
                } else {
                    TrackRow::new(("feedback-track", index), index)
                        .cover(index as u64 + 11)
                        .title(title)
                        .artists(artists)
                        .album(album)
                        .duration(duration)
                        .into_any_element()
                }
            })
            .collect();

        let theme = cx.theme();
        let album = if loading {
            // The same boxes as the loaded card below, bars centred in lines.
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .pb(px(6.))
                        .child(Skeleton::new().size(px(176.)).rounded(theme.radius_md)),
                )
                .child(
                    div().h(line(theme.text_body)).flex().items_center().child(
                        Skeleton::new()
                            .w(px(132.))
                            .h(px(11.))
                            .rounded(theme.radius_xs),
                    ),
                )
                .child(
                    div().h(line(theme.text_small)).flex().items_center().child(
                        Skeleton::new()
                            .w(px(84.))
                            .h(px(9.))
                            .rounded(theme.radius_xs),
                    ),
                )
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .pb(px(6.))
                        .child(Cover::new(23, px(176.)).radius(theme.radius_md)),
                )
                .child(div().font_weight(FontWeight::MEDIUM).child("夏日剪影"))
                .child(
                    div()
                        .text_size(theme.text_small)
                        .text_color(theme.text_secondary)
                        .child("七号公园"),
                )
        };

        card("Skeleton", "加载时占位，形状和真实内容一致", cx)
            .child(
                row()
                    .child(
                        Toggle::new("skeleton-loading", loading)
                            .on_change(Self::toggle(cx, |this, next| this.loading = next)),
                    )
                    .child(
                        div()
                            .text_color(cx.theme().text_secondary)
                            .child(if loading { "加载中" } else { "已加载" }),
                    ),
            )
            .child(div().flex().flex_col().children(rows))
            .child(div().w(px(176.)).child(album))
    }
}

/// Height of a line of text of `size`: gpui's default line height is 1.618 em.
fn line(size: Pixels) -> Pixels {
    size * 1.618
}

/// A track row while it loads: the geometry of `TrackRow` with bars in place
/// of the text and a block in place of the artwork.
fn skeleton_row((title, artists, album): (f32, f32, f32), cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let comfortable = cx.experiment::<TrackRowDensity>() == TrackRowDensity::Comfortable;
    let bar = |width: gpui::DefiniteLength, height: f32| {
        Skeleton::new()
            .w(width)
            .h(px(height))
            .rounded(theme.radius_xs)
    };
    // Each bar sits centred in a box as tall as the line it replaces.
    let title_line = div()
        .h(line(theme.text_body))
        .flex()
        .items_center()
        .child(bar(relative(title), 11.));
    let artists_line = div()
        .h(line(theme.text_small))
        .flex()
        .items_center()
        .child(bar(relative(artists), 9.));
    let heading = if comfortable {
        div()
            .flex()
            .flex_col()
            .gap(px(3.))
            .child(title_line)
            .child(artists_line)
    } else {
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(title_line.flex_1())
            .child(artists_line.flex_1())
    };

    div()
        .h(TrackRow::height(cx))
        .w_full()
        .flex()
        .items_center()
        .gap(px(12.))
        .px(px(8.))
        .child(
            div()
                .flex_none()
                .w(px(28.))
                .flex()
                .justify_center()
                .child(bar(px(14.).into(), 9.)),
        )
        .when(comfortable, |row| {
            row.child(
                Skeleton::new()
                    .flex_none()
                    .size(px(40.))
                    .rounded(theme.radius_sm),
            )
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .items_center()
                .gap(px(12.))
                .border_b_1()
                .border_color(theme.divider)
                .child(heading.flex_1().min_w_0())
                .child(
                    div()
                        .flex_none()
                        .w(px(220.))
                        .child(bar(px(album).into(), 10.)),
                )
                .child(
                    div()
                        .flex_none()
                        .w(px(48.))
                        .flex()
                        .justify_end()
                        .child(bar(px(28.).into(), 9.)),
                ),
        )
}

impl Render for FeedbackDemo {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(self.dialogs(cx))
            .child(self.toasts(cx))
            .child(self.skeletons(cx))
    }
}
