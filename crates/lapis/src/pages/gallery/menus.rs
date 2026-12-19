//! Gallery cards for menus, the context menu, the dropdown menu and the popover.

use std::collections::BTreeSet;
use std::ops::Range;

use gpui::{
    App, Context, Entity, FontWeight, IntoElement, Render, SharedString, UniformListScrollHandle,
    WeakEntity, Window, div, prelude::*, px, uniform_list,
};
use gpui_base::Scrollbar;
use lapis_ui::{
    ActiveTheme, Button, ContextMenu, DropdownMenu, Icon, IconButton, IconName, Menu, MenuItem,
    MenuPanel, PanelAlign, Popover, PopoverHandle, Slider, SliderState, TrackRow,
};

/// Rows of the virtual list in the context menu card.
const TRACKS: usize = 40;
const PLACES: [&str; 8] = [
    "午夜",
    "晚风",
    "海岸",
    "纸飞机",
    "雨季",
    "旧城",
    "星光",
    "白昼",
];
const THINGS: [&str; 5] = ["电台", "来信", "列车", "回声", "频率"];
const ARTISTS: [&str; 6] = [
    "林屿",
    "青柠计划",
    "南塔",
    "白昼信号",
    "雾港乐队",
    "纸船与鲸",
];
const ALBUMS: [&str; 4] = ["第七号仓库", "慢镜头", "潮汐备忘录", "二十四小时便利店"];
const PLAYLISTS: [&str; 5] = [
    "我喜欢的音乐",
    "通勤路上",
    "深夜写代码",
    "周末慢下来",
    "跑步 160 BPM",
];
const SORTS: [&str; 5] = ["默认", "标题", "歌手", "专辑", "时长"];
const QUALITIES: [(&str, &str); 4] = [
    ("标准", "128 kbps"),
    ("极高", "320 kbps"),
    ("无损", "FLAC · 16 bit / 44.1 kHz"),
    ("Hi-Res", "FLAC · 24 bit / 96 kHz"),
];

fn title(index: usize) -> String {
    format!(
        "{}{}",
        PLACES[index % PLACES.len()],
        THINGS[index / PLACES.len() % THINGS.len()]
    )
}

fn duration(index: usize) -> String {
    let seconds = 150 + index * 47 % 140;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// Which card's note a chosen item updates.
type Note = fn(&mut MenusDemo) -> &mut SharedString;

pub struct MenusDemo {
    menu_note: SharedString,
    context_note: SharedString,
    dropdown_note: SharedString,
    lyrics: bool,
    desktop_lyrics: bool,
    selected: Option<usize>,
    liked: BTreeSet<usize>,
    sort: usize,
    descending: bool,
    quality: usize,
    volume: Entity<SliderState>,
    tracks: UniformListScrollHandle,
}

impl MenusDemo {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let volume = cx.new(|_| SliderState::new().min(0.).max(100.).default_value(64.));
        cx.observe(&volume, |_, _, cx| cx.notify()).detach();
        Self {
            menu_note: "还没有选过".into(),
            context_note: "右键点一行".into(),
            dropdown_note: "还没有选过".into(),
            lyrics: true,
            desktop_lyrics: false,
            selected: None,
            liked: BTreeSet::new(),
            sort: 0,
            descending: false,
            quality: 2,
            volume,
            tracks: UniformListScrollHandle::new(),
        }
    }

    /// A handler that changes the demo and redraws it.
    fn act(
        this: &WeakEntity<Self>,
        change: impl Fn(&mut Self) + 'static,
    ) -> impl Fn(&mut Window, &mut App) + 'static {
        let this = this.clone();
        move |_, cx| {
            let _ = this.update(cx, |demo, cx| {
                change(demo);
                cx.notify();
            });
        }
    }

    /// A handler that writes `text` into the note of a card.
    fn note(
        this: &WeakEntity<Self>,
        note: Note,
        text: impl Into<SharedString>,
    ) -> impl Fn(&mut Window, &mut App) + 'static {
        let text = text.into();
        Self::act(this, move |demo| *note(demo) = text.clone())
    }

    fn playlists(this: &WeakEntity<Self>, note: Note, subject: &str) -> Menu {
        PLAYLISTS.iter().fold(
            Menu::new()
                .item(
                    MenuItem::new("新建歌单")
                        .icon(IconName::Plus)
                        .on_select(Self::note(this, note, format!("新建歌单 · {subject}"))),
                )
                .separator()
                .label("我的歌单"),
            |menu, name| {
                menu.item(MenuItem::new(*name).on_select(Self::note(
                    this,
                    note,
                    format!("添加到「{name}」 · {subject}"),
                )))
            },
        )
    }

    fn track_menu(this: &WeakEntity<Self>, index: usize, cx: &App) -> Menu {
        let liked = this
            .upgrade()
            .is_some_and(|demo| demo.read(cx).liked.contains(&index));
        let name = title(index);
        let note: Note = |demo| &mut demo.context_note;
        let said = |label: &str| Self::note(this, note, format!("{label} · {name}"));
        let like = if liked {
            MenuItem::new("取消收藏").icon(IconName::HeartFilled)
        } else {
            MenuItem::new("收藏").icon(IconName::Heart)
        };
        let like_note: SharedString =
            format!("{} · {name}", if liked { "取消收藏" } else { "收藏" }).into();
        Menu::new()
            .item(
                MenuItem::new("播放")
                    .icon(IconName::Play)
                    .on_select(said("播放")),
            )
            .item(
                MenuItem::new("下一首播放")
                    .icon(IconName::ListStart)
                    .on_select(said("下一首播放")),
            )
            .item(
                MenuItem::new("添加到歌单")
                    .icon(IconName::ListPlus)
                    .submenu(Self::playlists(this, note, &name)),
            )
            .item(like.on_select(Self::act(this, move |demo| {
                if !demo.liked.remove(&index) {
                    demo.liked.insert(index);
                }
                demo.context_note = like_note.clone();
            })))
            .item(
                MenuItem::new("下载")
                    .icon(IconName::Download)
                    .hint("VIP")
                    .disabled(true),
            )
            .item(
                MenuItem::new("复制链接")
                    .icon(IconName::Copy)
                    .hint("Ctrl+C")
                    .on_select(said("复制链接")),
            )
            .separator()
            .item(
                MenuItem::new("从歌单删除")
                    .icon(IconName::Trash)
                    .danger()
                    .on_select(said("从歌单删除")),
            )
    }

    fn sort_menu(this: &WeakEntity<Self>, cx: &App) -> Menu {
        let Some(demo) = this.upgrade() else {
            return Menu::new();
        };
        let (sort, descending) = (demo.read(cx).sort, demo.read(cx).descending);
        let menu = SORTS.iter().enumerate().fold(
            Menu::new().label("排序方式"),
            |menu, (index, name)| {
                let text: SharedString = format!("按{name}排序").into();
                menu.item(
                    MenuItem::new(*name)
                        .checked(index == sort)
                        .on_select(Self::act(this, move |demo| {
                            demo.sort = index;
                            demo.dropdown_note = text.clone();
                        })),
                )
            },
        );
        menu.separator()
            .label("顺序")
            .item(
                MenuItem::new("升序")
                    .checked(!descending)
                    .on_select(Self::act(this, |demo| {
                        demo.descending = false;
                        demo.dropdown_note = "升序".into();
                    })),
            )
            .item(
                MenuItem::new("降序")
                    .checked(descending)
                    .on_select(Self::act(this, |demo| {
                        demo.descending = true;
                        demo.dropdown_note = "降序".into();
                    })),
            )
    }

    fn more_menu(this: &WeakEntity<Self>) -> Menu {
        let note: Note = |demo| &mut demo.dropdown_note;
        Menu::new()
            .item(
                MenuItem::new("播放全部")
                    .icon(IconName::PlayFilled)
                    .on_select(Self::note(this, note, "播放全部")),
            )
            .item(
                MenuItem::new("随机播放")
                    .icon(IconName::Shuffle)
                    .on_select(Self::note(this, note, "随机播放")),
            )
            .item(
                MenuItem::new("下载全部")
                    .icon(IconName::Download)
                    .on_select(Self::note(this, note, "下载全部")),
            )
            .item(
                MenuItem::new("分享").submenu(
                    Menu::new()
                        .item(
                            MenuItem::new("复制链接")
                                .icon(IconName::Copy)
                                .hint("Ctrl+C")
                                .on_select(Self::note(this, note, "复制歌单链接")),
                        )
                        .item(
                            MenuItem::new("生成分享海报")
                                .icon(IconName::Sparkles)
                                .on_select(Self::note(this, note, "生成分享海报")),
                        )
                        .item(MenuItem::new("发送到手机").disabled(true)),
                ),
            )
            .separator()
            .item(
                MenuItem::new("删除歌单")
                    .icon(IconName::Trash)
                    .danger()
                    .on_select(Self::note(this, note, "删除歌单")),
            )
    }

    /// Every kind of entry, for the inline preview.
    fn preview_menu(&self, this: &WeakEntity<Self>) -> Menu {
        let note: Note = |demo| &mut demo.menu_note;
        Menu::new()
            .label("正在播放")
            .item(
                MenuItem::new("暂停")
                    .icon(IconName::Pause)
                    .hint("Space")
                    .on_select(Self::note(this, note, "暂停")),
            )
            .item(
                MenuItem::new("下一首")
                    .icon(IconName::SkipForward)
                    .hint("Ctrl+→")
                    .on_select(Self::note(this, note, "下一首")),
            )
            .separator()
            .item(
                MenuItem::new("显示歌词")
                    .checked(self.lyrics)
                    .on_select(Self::act(this, |demo| {
                        demo.lyrics = !demo.lyrics;
                        demo.menu_note = "显示歌词".into();
                    })),
            )
            .item(
                MenuItem::new("桌面歌词")
                    .checked(self.desktop_lyrics)
                    .on_select(Self::act(this, |demo| {
                        demo.desktop_lyrics = !demo.desktop_lyrics;
                        demo.menu_note = "桌面歌词".into();
                    })),
            )
            .separator()
            .item(
                MenuItem::new("添加到歌单")
                    .icon(IconName::ListPlus)
                    .submenu(Self::playlists(this, note, "正在播放")),
            )
            .item(
                MenuItem::new("下载")
                    .icon(IconName::Download)
                    .hint("VIP")
                    .disabled(true),
            )
            .item(
                MenuItem::new("分享给一个名字很长很长、长到一行放不下只好截断的好友")
                    .icon(IconName::Copy)
                    .on_select(Self::note(this, note, "分享")),
            )
            .separator()
            .item(
                MenuItem::new("从播放列表移除")
                    .icon(IconName::X)
                    .danger()
                    .on_select(Self::note(this, note, "从播放列表移除")),
            )
    }

    fn note_line(text: &SharedString, cx: &App) -> impl IntoElement {
        div()
            .text_size(cx.theme().text_small)
            .text_color(cx.theme().text_secondary)
            .child(format!("上次选择：{text}"))
    }
}

impl Render for MenusDemo {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let menu_note: Note = |demo| &mut demo.menu_note;

        let menu = super::card(
            "Menu",
            "原地画出的菜单：悬停高亮，点击触发；右边是子菜单的样子",
            cx,
        )
        .child(
            super::row()
                .items_start()
                .child(MenuPanel::new("menu-preview", self.preview_menu(&this)))
                .child(MenuPanel::new(
                    "menu-preview-submenu",
                    Self::playlists(&this, menu_note, "正在播放"),
                )),
        )
        .child(Self::note_line(&self.menu_note, cx));

        let rows = uniform_list(
            "menu-demo-tracks",
            TRACKS,
            cx.processor(|this, range: Range<usize>, _, cx| {
                let demo = cx.entity().downgrade();
                range
                    .map(|index| {
                        let target = ("menu-demo-track", index);
                        let row = TrackRow::new(("menu-demo-row", index), index)
                            .title(title(index))
                            .artists(ARTISTS[index % ARTISTS.len()])
                            .album(ALBUMS[index % ALBUMS.len()])
                            .duration(duration(index))
                            .selected(
                                this.selected == Some(index) || ContextMenu::is_open(target, cx),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.selected = Some(index);
                                cx.notify();
                            }));
                        let demo = demo.clone();
                        ContextMenu::new(target, row, move |_, cx| {
                            Self::track_menu(&demo, index, cx)
                        })
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.tracks)
        .h(TrackRow::height(cx) * 5.);
        let context = super::card(
            "ContextMenu",
            "右键点一行，在指针处打开；再右键另一行会移过去。列表是虚拟列表，行会被回收",
            cx,
        )
        .child(
            div()
                .relative()
                .child(rows)
                .child(Scrollbar::vertical(&self.tracks)),
        )
        .child(Self::note_line(&self.context_note, cx));

        let sort = DropdownMenu::new(
            "sort-menu",
            Button::new("sort-trigger", format!("排序：{}", SORTS[self.sort]))
                .icon(IconName::Sliders),
            {
                let this = this.clone();
                move |_, cx| Self::sort_menu(&this, cx)
            },
        );
        let more = DropdownMenu::new(
            "more-menu",
            IconButton::new("more-trigger", IconName::Ellipsis).tooltip("更多"),
            {
                let this = this.clone();
                move |_, _| Self::more_menu(&this)
            },
        )
        .align(PanelAlign::End);
        let dropdown = super::card(
            "DropdownMenu",
            "按钮下方打开，再点一次关闭；左边对齐起始边，右边对齐末尾边",
            cx,
        )
        .child(
            super::row()
                .child(sort)
                .child(Self::note_line(&self.dropdown_note, cx))
                .child(div().flex_1())
                .child(more),
        );

        let level = self.volume.read(cx).value().end();
        let volume_icon = match level {
            level if level <= 0. => IconName::VolumeX,
            level if level < 50. => IconName::Volume1,
            _ => IconName::Volume2,
        };
        let volume = Popover::new(
            "volume-popover",
            IconButton::new("volume-trigger", volume_icon).tooltip("音量"),
            {
                let slider = self.volume.clone();
                move |_: &PopoverHandle, _, cx| {
                    let theme = cx.theme();
                    div()
                        .w(px(220.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            Icon::new(volume_icon)
                                .size(px(16.))
                                .color(theme.text_secondary),
                        )
                        .child(div().flex_1().child(Slider::new(&slider)))
                        .child(
                            div()
                                .w(px(26.))
                                .flex()
                                .justify_end()
                                .text_size(theme.text_small)
                                .text_color(theme.text_secondary)
                                .child(format!("{level:.0}")),
                        )
                }
            },
        )
        .align(PanelAlign::Center)
        .above();

        let chosen = self.quality;
        let quality = Popover::new(
            "quality-popover",
            Button::new("quality-trigger", format!("音质：{}", QUALITIES[chosen].0)),
            {
                let this = this.clone();
                move |handle: &PopoverHandle, _, cx| {
                    let theme = cx.theme();
                    let hover = theme.hover;
                    div()
                        .w(px(260.))
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .px(px(8.))
                                .pb(px(6.))
                                .text_size(theme.text_caption)
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_tertiary)
                                .child("在线播放音质"),
                        )
                        .children(QUALITIES.iter().enumerate().map(|(index, (name, detail))| {
                            let (handle, this) = (handle.clone(), this.clone());
                            div()
                                .id(index)
                                .h(px(44.))
                                .px(px(8.))
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .rounded(theme.radius_sm)
                                .hover(move |style| style.bg(hover))
                                .on_click(move |_, window, cx| {
                                    let _ = this.update(cx, |demo, cx| {
                                        demo.quality = index;
                                        cx.notify();
                                    });
                                    handle.close(window, cx);
                                })
                                .child(div().flex_none().size(px(16.)).children(
                                    (index == chosen).then(|| {
                                        Icon::new(IconName::Check).size(px(15.)).color(theme.accent)
                                    }),
                                ))
                                .child(
                                    div().flex().flex_col().gap(px(2.)).child(*name).child(
                                        div()
                                            .text_size(theme.text_small)
                                            .text_color(theme.text_tertiary)
                                            .child(*detail),
                                    ),
                                )
                        }))
                }
            },
        );
        let popovers = super::card(
            "Popover",
            "点按钮打开，点外面或按 Esc 关闭；音量向上打开，放不下时换到另一侧",
            cx,
        )
        .child(
            super::row().child(volume).child(quality).child(
                div()
                    .text_size(cx.theme().text_small)
                    .text_color(cx.theme().text_secondary)
                    .child(format!("音量 {level:.0} · 音质 {}", QUALITIES[chosen].0)),
            ),
        );

        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(menu)
            .child(context)
            .child(dropdown)
            .child(popovers)
    }
}
