//! Gallery cards for checkboxes, selects, text fields, tabs and avatars, and for
//! controls that require an account.

use std::{sync::Arc, time::Duration};

use gpui::{
    ClickEvent, Context, Div, Entity, Focusable as _, ImageFrame, IntoElement, Render, RenderImage,
    SharedString, Window, div, prelude::*, px,
};
use lapis_ui::{
    ActiveTheme, Avatar, Button, ButtonVariant, Checkbox, Dialog, IconButton, IconName, InputState,
    Select, SelectOption, Tabs, TextArea, TextField, TextareaState, TipAnchor,
};

use super::{card, row};

const SECTIONS: [&str; 5] = ["歌曲", "专辑", "歌手", "歌单", "播客"];
const LIBRARY: [&str; 4] = ["全部", "最近播放", "本地与下载", "云盘"];
const TRACKS: [&str; 3] = ["雾港来信", "夜航的鲸", "Paper Lanterns"];
/// Label and detail of each audio quality. The last one is unavailable.
const QUALITIES: [(&str, &str); 5] = [
    ("标准", "128 kbps"),
    ("较高", "192 kbps"),
    ("极高", "320 kbps"),
    ("无损", "FLAC"),
    ("Hi-Res", "24 bit"),
];

pub struct FormsDemo {
    lyrics: bool,
    tracks: [bool; 3],
    quality: usize,
    timer: usize,
    timers: Vec<SelectOption>,
    section: usize,
    library: usize,
    portrait: Option<Arc<RenderImage>>,
    name: Entity<InputState>,
    /// The name field in the dialog for a new playlist.
    new_name: Entity<InputState>,
    address: Entity<InputState>,
    about: Entity<TextareaState>,
    creating: bool,
    private: bool,
    /// Whether the user tried to create a playlist without a name.
    nameless: bool,
    likes: TipAnchor,
}

impl FormsDemo {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            lyrics: true,
            tracks: [true, false, true],
            quality: 2,
            timer: 3,
            timers: (1..=24)
                .map(|step| SelectOption::new(format!("{} 分钟后", step * 5)))
                .collect(),
            section: 0,
            library: 1,
            portrait: portrait(),
            name: cx.new(|cx| InputState::new(window, cx).placeholder("歌单的名字")),
            new_name: cx.new(|cx| InputState::new(window, cx).placeholder("歌单的名字")),
            address: cx.new(|cx| InputState::new(window, cx).placeholder("127.0.0.1")),
            about: cx.new(|cx| TextareaState::new(window, cx).placeholder("说说这个歌单")),
            creating: false,
            private: false,
            nameless: false,
            likes: TipAnchor::new(),
        }
    }

    /// Returns a handler that changes the demo and redraws it.
    fn set<T: 'static>(
        cx: &mut Context<Self>,
        change: impl Fn(&mut Self, T) + 'static,
    ) -> impl Fn(T, &mut Window, &mut gpui::App) + 'static {
        let this = cx.entity().downgrade();
        move |value, _, cx| {
            let _ = this.update(cx, |this, cx| {
                change(this, value);
                cx.notify();
            });
        }
    }
}

/// Text fields, and a dialog that focuses a field when it opens.
impl FormsDemo {
    fn fields(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let wrong = !self.address.read(cx).value().is_empty()
            && self
                .address
                .read(cx)
                .value()
                .parse::<std::net::IpAddr>()
                .is_err();
        let close = |this: &mut Self, cx: &mut Context<Self>| {
            this.creating = false;
            cx.notify();
        };
        let this = cx.entity().downgrade();
        let create = Dialog::new("create-playlist", self.creating)
            .title("新建歌单")
            .begin_with(&self.new_name, cx)
            .on_close(move |_, cx| {
                let _ = this.update(cx, close);
            })
            .child(
                TextField::new("playlist-name", &self.new_name)
                    .max(40)
                    .error(self.nameless.then_some("先起个名字")),
            )
            .child(
                Checkbox::new("playlist-private", self.private)
                    .label("只有自己能看到")
                    .on_change(Self::set(cx, |this, next| this.private = next)),
            )
            .button(
                Button::new("create-cancel", "取消")
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| close(this, cx))),
            )
            .button(
                Button::new("create-go", "创建")
                    .variant(ButtonVariant::Primary)
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.nameless = this.new_name.read(cx).value().trim().is_empty();
                        if this.nameless {
                            this.new_name.focus_handle(cx).focus(window, cx);
                            return cx.notify();
                        }
                        close(this, cx);
                    })),
            );
        card(
            "TextField 和 TextArea",
            "聚焦时边框变主色；写到上限就写不进去；出错时说明在下面",
            cx,
        )
        .child(
            row()
                .items_start()
                .gap(px(28.))
                .child(
                    labelled(
                        "最多 40 字",
                        TextField::new("field-name", &self.name).max(40),
                        cx,
                    )
                    .w(px(220.)),
                )
                .child(
                    labelled(
                        "会出错的",
                        TextField::new("field-address", &self.address)
                            .error(wrong.then_some("这不是一个 IP 地址")),
                        cx,
                    )
                    .w(px(220.)),
                )
                .child(
                    labelled(
                        "多行",
                        TextArea::new("field-about", &self.about).max(1_000),
                        cx,
                    )
                    .w(px(280.)),
                ),
        )
        .child(
            row().child(Button::new("open-create", "新建歌单").on_click(cx.listener(
                |this, _: &ClickEvent, _, cx| {
                    this.creating = true;
                    cx.notify();
                },
            ))),
        )
        .child(create)
    }

    fn without_account(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let why = |what: &str| Some(SharedString::from(format!("登录后才能{what}")));
        let likes = self.likes.clone();
        card(
            "没登录时",
            "淡的，点了不做事，马上写为什么；悬停照常出提示",
            cx,
        )
        .child(
            row()
                .child(
                    IconButton::new("locked-like", IconName::Heart)
                        .tooltip("喜欢")
                        .locked(why("喜欢")),
                )
                .child(
                    Button::new("locked-keep", "收藏")
                        .icon(IconName::Plus)
                        .locked(why("收藏")),
                )
                .child(self.likes.wrap(Button::new("flash", "马上写一句").on_click(
                    move |_, window, cx| likes.flash("已添加到我喜欢的音乐", window, cx),
                ))),
        )
    }
}

/// A made-up portrait: a soft diagonal gradient, generated once.
fn portrait() -> Option<Arc<RenderImage>> {
    const SIZE: u32 = 96;
    let mut bgra = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let t = (x + y) as f32 / (2 * SIZE) as f32;
            let r = 240. - 120. * t;
            let g = 140. + 40. * t;
            let b = 120. + 120. * t;
            bgra.extend_from_slice(&[b as u8, g as u8, r as u8, 255]);
        }
    }
    let frame = ImageFrame::from_bgra(SIZE, SIZE, bgra, Duration::ZERO).ok()?;
    Some(Arc::new(RenderImage::from_frames([frame])))
}

/// A short note beside a control.
fn note(text: impl Into<SharedString>, cx: &gpui::App) -> Div {
    div()
        .text_size(cx.theme().text_small)
        .text_color(cx.theme().text_tertiary)
        .child(text.into())
}

/// A column with a caption above a control, to show one of its states.
fn labelled(caption: &'static str, control: impl IntoElement, cx: &gpui::App) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(note(caption, cx))
        .child(control)
}

impl Render for FormsDemo {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let picked = self.tracks.iter().filter(|&&on| on).count();
        let all = picked == TRACKS.len();
        let checkboxes = card("Checkbox", "勾选时填充渐变；点文字也能切换", cx)
            .child(
                row()
                    .child(
                        Checkbox::new("lyrics", self.lyrics)
                            .label("下载时同时保存歌词")
                            .on_change(Self::set(cx, |this, next| this.lyrics = next)),
                    )
                    .child(note(
                        if self.lyrics {
                            "已开启"
                        } else {
                            "已关闭"
                        },
                        cx,
                    )),
            )
            .child(
                row()
                    .gap(px(20.))
                    .child(Checkbox::new("unchecked", false).label("未勾选"))
                    .child(Checkbox::new("checked", true).label("已勾选"))
                    .child(
                        Checkbox::new("mixed", false)
                            .indeterminate(true)
                            .label("部分"),
                    )
                    .child(
                        Checkbox::new("disabled-off", false)
                            .disabled(true)
                            .label("禁用"),
                    )
                    .child(
                        Checkbox::new("disabled-on", true)
                            .disabled(true)
                            .label("禁用且已勾选"),
                    )
                    .child(Checkbox::new("bare-off", false))
                    .child(Checkbox::new("bare-on", true)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        Checkbox::new("all", all)
                            .indeterminate(picked > 0 && !all)
                            .label(format!("全选（{picked}/{}）", TRACKS.len()))
                            .on_change(Self::set(cx, |this, next| this.tracks = [next; 3])),
                    )
                    .child(div().flex().flex_col().gap(px(10.)).pl(px(24.)).children(
                        TRACKS.iter().enumerate().map(|(index, title)| {
                            Checkbox::new(("track", index), self.tracks[index])
                                .label(*title)
                                .on_change(Self::set(cx, move |this, next| {
                                    this.tracks[index] = next;
                                }))
                        }),
                    )),
            );

        let qualities = QUALITIES
            .iter()
            .enumerate()
            .map(|(index, (label, detail))| {
                SelectOption::new(*label)
                    .detail(*detail)
                    .disabled(index == QUALITIES.len() - 1)
            });
        let selects = card(
            "Select",
            "列表在按钮下方；方向键、回车、Esc；点外面关闭",
            cx,
        )
        .child(
            row()
                .items_start()
                .gap(px(28.))
                .child(labelled(
                    "音质",
                    Select::new("quality", self.quality)
                        .options(qualities)
                        .on_change(Self::set(cx, |this, index| this.quality = index)),
                    cx,
                ))
                .child(labelled(
                    "禁用",
                    Select::new("quality-disabled", 1)
                        .options([SelectOption::new("跟随系统"), SelectOption::new("扬声器")])
                        .disabled(true),
                    cx,
                ))
                .child(labelled(
                    "定时关闭（长列表）",
                    Select::new("timer", self.timer)
                        .options(self.timers.iter().cloned())
                        .on_change(Self::set(cx, |this, index| this.timer = index)),
                    cx,
                ))
                .child(labelled(
                    "当前",
                    note(
                        format!(
                            "{}音质，{} 分钟后关闭",
                            QUALITIES[self.quality].0,
                            (self.timer + 1) * 5
                        ),
                        cx,
                    ),
                    cx,
                )),
        );

        let tabs = card(
            "Tabs",
            "下划线滑到新标签，宽度随之变化；聚焦后可用左右键",
            cx,
        )
        .child(
            Tabs::new("sections", self.section)
                .items((0..).zip(SECTIONS))
                .divider(true)
                .on_change(Self::set(cx, |this, index| this.section = index)),
        )
        .child(note(format!("正在看：{}", SECTIONS[self.section]), cx))
        .child(
            div().pt(px(8.)).child(
                Tabs::new("library", self.library)
                    .items((0..).zip(LIBRARY))
                    .on_change(Self::set(cx, |this, index| this.library = index)),
            ),
        );

        let sizes = [20., 28., 40., 56., 72., 96.];
        let names = [
            "林间晚风",
            "Mira Holt",
            "苏青禾",
            "oliver",
            "陈一舟",
            "Kaito",
        ];
        let avatars = card("Avatar", "有图显示图片，否则显示名字首字或人像图标", cx)
            .child(
                row().gap(px(16.)).children(
                    sizes
                        .into_iter()
                        .zip(names)
                        .map(|(size, name)| Avatar::new(px(size)).name(name)),
                ),
            )
            .child(
                row()
                    .gap(px(16.))
                    .children(
                        ["白榆", "Nora", "Δelta", "叶知秋", "zoe", "柏舟"]
                            .into_iter()
                            .map(|name| Avatar::new(px(40.)).name(name)),
                    )
                    .child(Avatar::new(px(40.)))
                    .child(Avatar::new(px(28.)))
                    .children(
                        self.portrait
                            .clone()
                            .map(|image| Avatar::new(px(40.)).name("林间晚风").image(image)),
                    )
                    .children(
                        self.portrait
                            .clone()
                            .map(|image| Avatar::new(px(64.)).name("林间晚风").image(image)),
                    ),
            );

        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(checkboxes)
            .child(selects)
            .child(self.fields(cx))
            .child(self.without_account(cx))
            .child(tabs)
            .child(avatars)
    }
}
