mod feedback;
mod forms;
mod menus;

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, Context, Entity, FontWeight, Hsla, IntoElement, Pixels, Render, SharedString,
    Window, div, prelude::*, px, rgb,
};
use gpui_base::{Presence, Spring, spring};
use lapis_ui::{
    ActiveTheme, AppearanceMode, Badge, BadgeTone, BarState, Button, ButtonVariant, ColorScheme,
    ComponentMeta, ComponentUse, Cover, FloatRegion, Glass, GlassButton, Icon, IconButton,
    IconName, InputState, LikeButton, Link, LinkText, Logo, Mark, Menu, MenuItem, ModeButton,
    MorphStyle, NavItem, NowPlaying, PageFrame, PageScroll, PlayerBar, Progress, SearchField,
    Segmented, Slider, SliderState, Toggle, TrackColumn, TrackRow, component_meta, motion,
};

use crate::shell::navigator::{Headline, Page};

static META: ComponentMeta = component_meta!("GalleryPage");

/// Shows every component in each of its states and every kind of animation, for
/// review and comparison.
pub struct GalleryPage {
    toggle: bool,
    clicks: usize,
    nav: usize,
    segment: usize,
    search: Entity<InputState>,
    slider: Entity<SliderState>,
    playing: bool,
    liked: bool,
    mode: usize,
    motion: usize,
    /// Position of the demo player bar, from 0 to 1.
    position: f32,
    region: FloatRegion,
    scroll: PageScroll,
    /// Whether the spring demo rests at the far end.
    spring_end: bool,
    present: bool,
    /// Counts replays of the staggered entrance.
    replays: usize,
    menus: Entity<menus::MenusDemo>,
    feedback: Entity<feedback::FeedbackDemo>,
    forms: Entity<forms::FormsDemo>,
}

impl GalleryPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let slider = cx.new(|_| SliderState::new().min(0.).max(100.).default_value(64.));
        cx.observe(&slider, |_, _, cx| cx.notify()).detach();
        Self {
            toggle: true,
            clicks: 0,
            nav: 0,
            segment: 0,
            search: cx.new(|cx| InputState::new(window, cx).placeholder("搜索")),
            slider,
            playing: true,
            liked: false,
            mode: 0,
            motion: 0,
            position: 0.32,
            region: FloatRegion::new(),
            scroll: PageScroll::new(),
            spring_end: false,
            present: true,
            replays: 0,
            menus: cx.new(|cx| menus::MenusDemo::new(window, cx)),
            feedback: cx.new(|cx| feedback::FeedbackDemo::new(window, cx)),
            forms: cx.new(|cx| forms::FormsDemo::new(window, cx)),
        }
    }

    /// Returns a handler that changes the page and redraws it.
    fn set<E>(
        cx: &mut Context<Self>,
        change: impl Fn(&mut Self) + 'static,
    ) -> impl Fn(&E, &mut Window, &mut gpui::App) + 'static {
        cx.listener(move |this, _: &E, _, cx| {
            change(this);
            cx.notify();
        })
    }
}

impl Page for GalleryPage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn headline(_: &Entity<Self>, _: &mut Window, _: &mut gpui::App) -> Option<Headline> {
        None
    }
}

/// A titled card in the gallery.
pub(super) fn card(title: &'static str, note: &'static str, cx: &gpui::App) -> gpui::Div {
    let theme = cx.theme();
    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .p(px(18.))
        .rounded(theme.radius_lg)
        .bg(theme.raised)
        .border_1()
        .border_color(theme.border)
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(px(10.))
                .child(
                    div()
                        .text_size(theme.text_emphasis)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(
                    div()
                        .text_size(theme.text_small)
                        .text_color(theme.text_tertiary)
                        .child(note),
                ),
        )
}

pub(super) fn row() -> gpui::Div {
    div().flex().flex_wrap().items_center().gap(px(12.))
}

fn heading(text: &'static str, cx: &gpui::App) -> impl IntoElement {
    let theme = cx.theme();
    div()
        .pt(px(12.))
        .text_size(theme.text_title)
        .font_weight(FontWeight::BOLD)
        .child(text)
}

fn swatch(color: Hsla, label: &'static str, cx: &gpui::App) -> impl IntoElement {
    let theme = cx.theme();
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .w(px(96.))
                .h(px(48.))
                .rounded(theme.radius_md)
                .bg(color)
                .border_1()
                .border_color(theme.border),
        )
        .child(
            div()
                .text_size(theme.text_small)
                .text_color(theme.text_secondary)
                .child(label),
        )
}

fn type_sample(
    size: Pixels,
    weight: FontWeight,
    label: &'static str,
    cx: &gpui::App,
) -> impl IntoElement {
    let theme = cx.theme();
    div()
        .flex()
        .items_baseline()
        .gap(px(14.))
        .child(
            div()
                .w(px(110.))
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .child(label),
        )
        .child(
            div()
                .text_size(size)
                .font_weight(weight)
                .child("晚风里的 Garden 星の列車 0123456789"),
        )
}

impl Render for GalleryPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (scheme, mode) = (cx.theme().scheme, cx.theme().mode);
        let appearance = Segmented::new(
            "appearance",
            AppearanceMode::ALL
                .iter()
                .position(|&choice| choice == mode)
                .unwrap_or(0),
        )
        .items(AppearanceMode::ALL.iter().map(|mode| mode.name()))
        .on_change(|index, _, cx| {
            lapis_ui::set_appearance_mode(cx, AppearanceMode::ALL[index]);
        });
        let schemes = card("配色", "深色或浅色，加一个主色", cx)
            .child(row().child(appearance))
            .child(
                row()
                    .gap(px(18.))
                    .children(ColorScheme::ALL.iter().map(|&choice| {
                        let accent: Hsla = rgb(choice.accent).into();
                        let chosen = choice == scheme;
                        div()
                            .id(choice.id)
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(8.))
                            .cursor_pointer()
                            .on_click(move |_, _, cx| lapis_ui::set_color_scheme(cx, choice))
                            .child(
                                div()
                                    .size(px(40.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_full()
                                    .bg(accent)
                                    .border_2()
                                    .border_color(if chosen { cx.theme().text } else { accent })
                                    .children(chosen.then(|| {
                                        Icon::new(IconName::Check)
                                            .size(px(18.))
                                            .color(cx.theme().on_accent)
                                    })),
                            )
                            .child(
                                div()
                                    .text_size(cx.theme().text_small)
                                    .text_color(if chosen {
                                        cx.theme().text
                                    } else {
                                        cx.theme().text_secondary
                                    })
                                    .child(choice.name()),
                            )
                    })),
            );
        let logos = card("Logo", "小于 48 像素时图案放大一些", cx).child(
            row().children(
                Mark::ALL
                    .iter()
                    .flat_map(|&mark| [16., 24., 40.].map(|side| Logo::new(px(side)).mark(mark))),
            ),
        );

        let theme = cx.theme();
        let surfaces = card("表面", "从窗口往上一层比一层亮", cx).child(
            row()
                .child(swatch(theme.window, "window", cx))
                .child(swatch(theme.sidebar, "sidebar", cx))
                .child(swatch(theme.raised, "raised", cx))
                .child(swatch(theme.floating, "floating", cx))
                .child(swatch(theme.accent, "accent", cx))
                .child(swatch(theme.accent_soft, "accent_soft", cx)),
        );
        let typography = card("文字", "Segoe UI Variable，中日韩文字靠回退", cx).child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(type_sample(
                    theme.text_display,
                    FontWeight::BOLD,
                    "display 28",
                    cx,
                ))
                .child(type_sample(
                    theme.text_title,
                    FontWeight::BOLD,
                    "title 20",
                    cx,
                ))
                .child(type_sample(
                    theme.text_emphasis,
                    FontWeight::SEMIBOLD,
                    "emphasis 15",
                    cx,
                ))
                .child(type_sample(
                    theme.text_body,
                    FontWeight::NORMAL,
                    "body 13",
                    cx,
                ))
                .child(type_sample(
                    theme.text_small,
                    FontWeight::NORMAL,
                    "small 12",
                    cx,
                ))
                .child(type_sample(
                    theme.text_caption,
                    FontWeight::MEDIUM,
                    "caption 11",
                    cx,
                )),
        );

        let count = |this: &mut Self| this.clicks += 1;
        let buttons = card("Button", "主要、次要、幽灵；带图标、选中、禁用", cx).child(
            row()
                .child(
                    Button::new("primary", "主要")
                        .variant(ButtonVariant::Primary)
                        .on_click(Self::set(cx, count)),
                )
                .child(
                    Button::new("primary-icon", "播放全部")
                        .icon(IconName::PlayFilled)
                        .variant(ButtonVariant::Primary)
                        .on_click(Self::set(cx, count)),
                )
                .child(Button::new("secondary", "次要").on_click(Self::set(cx, count)))
                .child(
                    Button::new("secondary-icon", "随机播放")
                        .icon(IconName::Shuffle)
                        .on_click(Self::set(cx, count)),
                )
                .child(
                    Button::new("ghost", "幽灵")
                        .variant(ButtonVariant::Ghost)
                        .on_click(Self::set(cx, count)),
                )
                .child(Button::new("selected", "选中").selected(true))
                .child(Button::new("disabled", "禁用").disabled(true))
                .child(
                    Button::new("disabled-primary", "禁用")
                        .variant(ButtonVariant::Primary)
                        .disabled(true),
                )
                .child(
                    div()
                        .text_color(cx.theme().text_secondary)
                        .child(format!("点了 {} 次", self.clicks)),
                ),
        );

        let icon_buttons = card("IconButton", "悬停显示说明", cx).child(
            row()
                .child(IconButton::new("ib-ghost", IconName::Heart).tooltip("喜欢"))
                .child(
                    IconButton::new("ib-secondary", IconName::Download)
                        .variant(ButtonVariant::Secondary)
                        .tooltip("下载"),
                )
                .child(
                    IconButton::new("ib-primary", IconName::PlayFilled)
                        .variant(ButtonVariant::Primary)
                        .size(px(40.))
                        .icon_size(px(17.))
                        .tooltip("播放"),
                )
                .child(
                    IconButton::new("ib-colored", IconName::HeartFilled)
                        .color(cx.theme().accent)
                        .tooltip("已喜欢"),
                )
                .child(
                    IconButton::new("ib-disabled", IconName::ChevronLeft)
                        .disabled(true)
                        .tooltip("后退"),
                ),
        );

        let this = cx.entity().downgrade();
        let toggles = card("Toggle", "拇指用弹簧滑动，底色渐变", cx).child(
            row()
                .child(
                    Toggle::new("live", self.toggle).on_change(move |next, _, cx| {
                        let _ = this.update(cx, |this, cx| {
                            this.toggle = next;
                            cx.notify();
                        });
                    }),
                )
                .child(
                    div()
                        .w(px(24.))
                        .text_color(cx.theme().text_secondary)
                        .child(if self.toggle { "开" } else { "关" }),
                )
                .child(Toggle::new("off", false))
                .child(Toggle::new("on", true)),
        );

        let this = cx.entity().downgrade();
        let segmented = card("Segmented", "选中标记滑到新位置", cx).child(
            row().child(
                Segmented::new("segments", self.segment)
                    .items(["歌曲", "专辑", "歌手", "歌单"])
                    .on_change(move |index, _, cx| {
                        let _ = this.update(cx, |this, cx| {
                            this.segment = index;
                            cx.notify();
                        });
                    }),
            ),
        );

        let fields = card("SearchField 和 Slider", "点一下输入；拖动或点轨道", cx).child(
            row()
                .child(
                    div()
                        .w(px(280.))
                        .child(SearchField::new("gallery-search", &self.search).hint("Ctrl K")),
                )
                .child(div().w(px(240.)).child(Slider::new(&self.slider)))
                .child(
                    div()
                        .text_color(cx.theme().text_secondary)
                        .child(format!("{:.0}", self.slider.read(cx).value().end())),
                ),
        );

        let small = card(
            "Badge、Cover、Icon",
            "封面在有图片之前是按种子生成的渐变",
            cx,
        )
        .child(
            row()
                .child(Badge::new("无损").tone(BadgeTone::Gold))
                .child(Badge::new("Hi-Res").tone(BadgeTone::Gold))
                .child(Badge::new("VIP").tone(BadgeTone::Accent))
                .child(Badge::new("MV")),
        )
        .child(row().children(
            (0..8_u64).map(|seed| Cover::new(seed, px(56.)).radius(cx.theme().radius_md)),
        ))
        .child(
            row()
                .gap(px(10.))
                .children(IconName::ALL.iter().map(|&icon| {
                    Icon::new(icon)
                        .size(px(18.))
                        .color(cx.theme().text_secondary)
                })),
        );

        let navigation = card("NavItem", "", cx).child(
            div().w(px(220.)).flex().flex_col().children(
                [
                    (IconName::Compass, "发现"),
                    (IconName::Heart, "我喜欢的音乐"),
                    (IconName::Clock, "最近播放"),
                ]
                .into_iter()
                .enumerate()
                .map(|(index, (icon, label))| {
                    NavItem::new(("nav", index), icon, label)
                        .selected(self.nav == index)
                        .on_click(Self::set(cx, move |this| this.nav = index))
                }),
            ),
        );

        let tracks = card("TrackRow", "普通、选中、正在播放、过长、加载中、没有了", cx).child(
            div()
                .flex()
                .flex_col()
                .child(TrackRow::new("row-plain", 0).title("午夜电台").artists(LinkText::new("artists").text("林屿")).cell(TrackColumn::Album, "第七号仓库").cell(TrackColumn::Duration, "3:07"))
                .child(
                    TrackRow::new("row-selected", 1)
                        .title("Paper Letters")
                        .artists(LinkText::new("artists").text("Mono Harbor / 南塔"))
                        .cell(TrackColumn::Album, "Low Tide")
                        .cell(TrackColumn::Duration, "4:12")
                        .selected(true),
                )
                .child(
                    TrackRow::new("row-playing", 2)
                        .title("晚风里的 Garden")
                        .artists(LinkText::new("artists").text("青柠计划"))
                        .cell(TrackColumn::Album, "慢镜头")
                        .cell(TrackColumn::Duration, "2:58")
                        .playing(true),
                )
                .child(
                    TrackRow::new("row-long", 3)
                        .title("一个长到一行放不下、需要在末尾截断并显示省略号的曲名，用来检查截断是不是发生在该发生的地方")
                        .artists(LinkText::new("artists").text("青柠计划 / 白昼信号 / Kite & Co. / ゆきのまち / 南塔"))
                        .cell(TrackColumn::Album, "二十四小时便利店（十周年纪念版，附现场录音）")
                        .cell(TrackColumn::Duration, "12:48"),
                )
                .child(TrackRow::loading("row-loading", 4))
                .child(TrackRow::missing("row-missing", 5, "这首歌不在了")),
        );

        const MODES: [(IconName, &str); 5] = [
            (IconName::ListOrdered, "顺序播放"),
            (IconName::Repeat, "列表循环"),
            (IconName::RepeatOne, "单曲循环"),
            (IconName::Shuffle, "随机播放"),
            (IconName::HeartPulse, "心动模式"),
        ];
        let (icon, name) = MODES[self.mode];
        let this = cx.entity().downgrade();
        let (listed, clicked) = (this.clone(), this.clone());
        let mode = ModeButton::new(
            "gallery-mode",
            icon,
            name,
            move |_, _| {
                MODES
                    .iter()
                    .enumerate()
                    .fold(Menu::new(), |menu, (index, (icon, name))| {
                        let this = listed.clone();
                        menu.item(MenuItem::new(*name).icon(*icon).on_select(move |_, cx| {
                            let _ = this.update(cx, |this, cx| {
                                this.mode = index;
                                cx.notify();
                            });
                        }))
                    })
            },
            move |_, cx| {
                let next = clicked.update(cx, |this, cx| {
                    this.mode = (this.mode + 1) % MODES.len();
                    cx.notify();
                    this.mode
                });
                MODES[next.unwrap_or(0)].1.into()
            },
        )
        .style(MorphStyle::ALL[self.motion])
        .over(&self.region);
        let (sought, played, hearts) = (this.clone(), this.clone(), this.clone());
        let like = LikeButton::new("gallery-like", 7, self.liked, move |_, cx| {
            let _ = hearts.update(cx, |this, cx| {
                this.liked = !this.liked;
                cx.notify();
            });
            None
        });
        let length = Duration::from_secs(187);
        let bar = PlayerBar::new("gallery-player-bar", &self.region)
            .now(Some(NowPlaying {
                cover: 7.into(),
                title: Link::plain("晚风里的 Garden"),
                artists: Rc::new([Link::plain("青柠计划")]),
                progress: Progress {
                    at: length.mul_f32(self.position),
                    length,
                    speed: 0.,
                },
                state: BarState::Sounding,
                remark: None,
                marks: vec![like.into_any_element()],
                open: Rc::new(|_, _| {}),
                menu: Rc::new(|_, _| Menu::new()),
                place: FloatRegion::new(),
                is_away: false,
            }))
            .playing(self.playing)
            .mode(mode)
            .on_play_pause(move |_, cx| {
                let _ = played.update(cx, |this, cx| {
                    this.playing = !this.playing;
                    cx.notify();
                });
            })
            .on_seek(move |to, _, cx| {
                let _ = sought.update(cx, |this, cx| {
                    this.position = to;
                    cx.notify();
                });
            });
        let styles = Segmented::new("morph-style", self.motion)
            .items(MorphStyle::ALL.map(MorphStyle::name))
            .on_change(move |index, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.motion = index;
                    cx.notify();
                });
            });
        let player_bar = card(
            "PlayerBar、ModeButton",
            "沿着上边拖动跳转；点模式按钮看切换动画，右键列出全部",
            cx,
        )
        .child(div().h(px(64.)).mt(px(6.)).child(bar))
        .child(row().child(styles));

        let covers = |size: f32| {
            (0..12_u64).map(move |seed| Cover::new(seed * 7 + 2, px(size)).radius(px(0.)))
        };
        let under = (0..12_u64).map(|seed| {
            let words = div()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Hollow Parade 夏日花火"),
                )
                .child(
                    div()
                        .text_color(cx.theme().text_secondary)
                        .child("Astra Vale / 青柠计划"),
                );
            div()
                .flex_none()
                .h(px(60.))
                .flex()
                .items_center()
                .gap(px(12.))
                .child(Cover::new(seed * 7 + 2, px(44.)))
                .child(words)
        });
        // Glass over a scrolling list, like the player bar over a page.
        let scrolled = div()
            .relative()
            .h(px(230.))
            .child(
                div()
                    .id("under-glass")
                    .size_full()
                    .px(px(40.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .children(under),
            )
            .child(
                div()
                    .absolute()
                    .bottom(px(24.))
                    .left_0()
                    .right_0()
                    .h(px(64.))
                    .child(Glass::large(px(32.)).pane(cx)),
            );
        let glass = card("Glass", "上：小块。中：大块。下：压着列表", cx)
            .child(
                div()
                    .relative()
                    .h(px(90.))
                    .overflow_hidden()
                    .flex()
                    .children(covers(90.))
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(12.))
                            .children(["移上来变亮", "按下发光"].map(|label| {
                                GlassButton::new(label, px(18.))
                                    .h(px(36.))
                                    .px(px(16.))
                                    .flex()
                                    .items_center()
                                    .child(label)
                            })),
                    ),
            )
            .child(
                div()
                    .relative()
                    .h(px(150.))
                    .overflow_hidden()
                    .flex()
                    .children(covers(150.))
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(16.))
                            .children([0., 0.35, 0.72].map(|backing| {
                                div()
                                    .relative()
                                    .w(px(230.))
                                    .h(px(110.))
                                    .p(px(16.))
                                    .child(Glass::large(px(20.)).backing(backing).pane(cx))
                                    .child(
                                        div()
                                            .relative()
                                            .flex()
                                            .flex_col()
                                            .gap(px(4.))
                                            .child(format!("底色 {backing}"))
                                            .child(
                                                div()
                                                    .text_size(cx.theme().text_small)
                                                    .text_color(cx.theme().text_on_glass)
                                                    .child("玻璃上的次要文字用 text_on_glass"),
                                            ),
                                    )
                            })),
                    ),
            )
            .child(scrolled);

        // Animations.
        let travel = 360.;
        let lane = |name: &'static str,
                    note: &'static str,
                    policy: Spring,
                    window: &mut Window,
                    cx: &mut Context<Self>| {
            let left = spring(
                ("spring-demo", name),
                if self.spring_end { travel } else { 0. },
                policy,
                window,
                cx,
            );
            let theme = cx.theme();
            div()
                .flex()
                .items_center()
                .gap(px(14.))
                .child(div().w(px(64.)).font_weight(FontWeight::MEDIUM).child(name))
                .child(
                    div()
                        .relative()
                        .w(px(travel + 20.))
                        .h(px(20.))
                        .rounded_full()
                        .bg(theme.hover)
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .left(px(left))
                                .size(px(20.))
                                .rounded_full()
                                .bg(theme.accent)
                                .shadow(theme.glow()),
                        ),
                )
                .child(
                    div()
                        .text_size(theme.text_small)
                        .text_color(theme.text_tertiary)
                        .child(note),
                )
        };
        let lanes = [
            lane(
                "smooth",
                "0.5 秒，不过冲：页面、面板",
                motion::smooth(),
                window,
                cx,
            ),
            lane(
                "snappy",
                "0.5 秒，过冲一点：选中标记",
                motion::snappy(),
                window,
                cx,
            ),
            lane(
                "bouncy",
                "0.5 秒，看得见的回弹：少用",
                motion::bouncy(),
                window,
                cx,
            ),
            lane(
                "quick",
                "0.3 秒，不过冲：开关、滑块",
                motion::quick(),
                window,
                cx,
            ),
        ];
        let springs = card("弹簧", "位置和尺寸用弹簧；目标中途变了速度会接着走", cx)
            .child(div().flex().flex_col().gap(px(10.)).children(lanes))
            .child(
                row().child(
                    Button::new("spring-go", "走")
                        .on_click(Self::set(cx, |this| this.spring_end = !this.spring_end)),
                ),
            );

        let appearing = Presence::new("presence-demo", self.present)
            .transition(if self.present {
                motion::enter()
            } else {
                motion::exit()
            })
            .sample(window, cx);
        let this = cx.entity().downgrade();
        let theme = cx.theme();
        let presence = card("出现和消失", "淡入的同时上移 10 像素；消失更快", cx).child(
            row()
                .items_start()
                .child(Toggle::new("presence-toggle", self.present).on_change(
                    move |next, _, cx| {
                        let _ = this.update(cx, |this, cx| {
                            this.present = next;
                            cx.notify();
                        });
                    },
                ))
                .child(
                    div()
                        .w(px(300.))
                        .h(px(74.))
                        .children(appearing.should_render().then(|| {
                            div()
                                .mt(px(10. * (1. - appearing.progress)))
                                .opacity(appearing.progress)
                                .p(px(14.))
                                .rounded(theme.radius_lg)
                                .bg(theme.floating)
                                .border_1()
                                .border_color(theme.border_strong)
                                .shadow(theme.shadow_floating())
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child("已添加到播放队列"),
                                )
                                .child(
                                    div()
                                        .text_size(theme.text_small)
                                        .text_color(theme.text_secondary)
                                        .child("晚风里的 Garden"),
                                )
                        })),
                ),
        );

        let replays = self.replays;
        let entering: Vec<AnyElement> = [
            "午夜电台",
            "Paper Letters",
            "晚风里的 Garden",
            "蓝色海岸线",
            "Silent 列车",
            "星の回声",
        ]
        .into_iter()
        .enumerate()
        .map(|(index, title)| {
            let progress = motion::entrance(
                ("stagger-demo", replays * 16 + index),
                motion::stagger(index, 6),
                window,
                cx,
            );
            let theme = cx.theme();
            div()
                .h(px(36.))
                .flex()
                .items_center()
                .gap(px(12.))
                .pl(px(8. + 16. * (1. - progress)))
                .opacity(progress)
                .border_b_1()
                .border_color(theme.divider)
                .child(
                    div()
                        .w(px(20.))
                        .text_size(theme.text_small)
                        .text_color(theme.text_tertiary)
                        .child(format!("{:02}", index + 1)),
                )
                .child(SharedString::from(title))
                .into_any_element()
        })
        .collect();
        let stagger = card("依次入场", "每一行比上一行晚 40 毫秒", cx)
            .child(div().w(px(420.)).flex().flex_col().children(entering))
            .child(
                row().child(
                    Button::new("stagger-replay", "重播")
                        .on_click(Self::set(cx, |this| this.replays += 1)),
                ),
            );

        let page = PageFrame::new("gallery", &self.scroll).child(
            div()
                .relative()
                .child(self.scroll.title_marker())
                .max_w(px(980.))
                .flex()
                .flex_col()
                .gap(px(16.))
                .px(px(28.))
                .pt(px(4.))
                .pb(px(28.))
                .child(heading("主题", cx))
                .child(schemes)
                .child(logos)
                .child(surfaces)
                .child(typography)
                .child(heading("组件", cx))
                .child(buttons)
                .child(icon_buttons)
                .child(toggles)
                .child(segmented)
                .child(fields)
                .child(small)
                .child(navigation)
                .child(tracks)
                .child(player_bar)
                .child(glass)
                .child(self.menus.clone())
                .child(self.feedback.clone())
                .child(self.forms.clone())
                .child(heading("动画", cx))
                .child(springs)
                .child(presence)
                .child(stagger),
        );
        ComponentUse::new(&META).tag(page)
    }
}
