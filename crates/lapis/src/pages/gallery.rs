use gpui::{Context, IntoElement, Render, SharedString, Window, div, prelude::*};
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, ComponentMeta, ComponentUse, NavItem, Toggle, TrackRow,
    component_meta,
};

static META: ComponentMeta = component_meta!("GalleryPage");

/// Every component in each of its states, to look at and to pick from.
pub struct GalleryPage {
    toggle: bool,
    clicks: usize,
    nav: usize,
}

impl GalleryPage {
    pub fn new() -> Self {
        Self {
            toggle: true,
            clicks: 0,
            nav: 0,
        }
    }
}

impl Render for GalleryPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let section = |title: &'static str| {
            div().flex().flex_col().gap_3().child(
                div()
                    .text_size(theme.text_small)
                    .text_color(theme.text_muted)
                    .child(title),
            )
        };
        let row = || div().flex().flex_wrap().items_center().gap_3();

        let buttons = section("Button").child(
            row()
                .child(
                    Button::new("primary", "主要")
                        .variant(ButtonVariant::Primary)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.clicks += 1;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("secondary", "次要").on_click(cx.listener(|this, _, _, cx| {
                        this.clicks += 1;
                        cx.notify();
                    })),
                )
                .child(Button::new("ghost", "幽灵").variant(ButtonVariant::Ghost))
                .child(Button::new("selected", "选中").selected(true))
                .child(Button::new("disabled", "禁用").disabled(true))
                .child(
                    div()
                        .text_color(theme.text_muted)
                        .child(format!("点了 {} 次", self.clicks)),
                ),
        );

        let this = cx.entity().downgrade();
        let toggles = section("Toggle").child(
            row()
                .child(
                    Toggle::new("live", self.toggle).on_change(move |next, _, cx| {
                        let _ = this.update(cx, |this, cx| {
                            this.toggle = next;
                            cx.notify();
                        });
                    }),
                )
                .child(div().text_color(theme.text_muted).child(if self.toggle {
                    "开"
                } else {
                    "关"
                }))
                .child(Toggle::new("off", false))
                .child(Toggle::new("on", true)),
        );

        let navigation = section("NavItem").child(
            div().w_64().flex().flex_col().gap_1().children(
                ["发现", "我的歌单", "最近播放"]
                    .into_iter()
                    .enumerate()
                    .map(|(index, label)| {
                        NavItem::new(SharedString::from(format!("nav-{index}")), label)
                            .selected(self.nav == index)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.nav = index;
                                cx.notify();
                            }))
                    }),
            ),
        );

        let tracks = section("TrackRow").child(
            div()
                .flex()
                .flex_col()
                .child(TrackRow::new("row-plain", 0).title("午夜电台").artists("林屿").album("第七号仓库").duration("3:07"))
                .child(
                    TrackRow::new("row-selected", 1)
                        .title("Paper Letters")
                        .artists("Mono Harbor / 南塔")
                        .album("Low Tide")
                        .duration("4:12")
                        .selected(true),
                )
                .child(
                    TrackRow::new("row-long", 2)
                        .title("一个长到一行放不下、需要在末尾截断并显示省略号的曲名，用来检查截断是不是发生在该发生的地方")
                        .artists("青柠计划 / 白昼信号 / Kite & Co. / ゆきのまち / 南塔")
                        .album("二十四小时便利店（十周年纪念版，附现场录音）")
                        .duration("12:48"),
                ),
        );

        let page = div()
            .id("gallery")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_8()
            .p_6()
            .child(buttons)
            .child(toggles)
            .child(navigation)
            .child(tracks);
        ComponentUse::new(&META).tag(page)
    }
}
