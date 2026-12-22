//! Colours, sizes, motion, and which of the home pages.

use gpui::{Context, Window};
use lapis_store::Settings;
use lapis_store::settings::{Accent, Appearance, Home, Motion, TextSize, Theme};
use lapis_ui::IconName;

use super::item::{Group, Item, setting};
use super::parts::{self, Framing, Picture, button, dots, pictures, quiet_button, segments};
use super::{Shows, art, close};
use crate::route::Route;
use crate::services::looks;
use crate::{navigator, sidebar};

pub struct Content;

impl Content {
    pub fn new(_: &mut Window, _: &mut Context<Self>) -> Self {
        Self
    }
}

/// The colour scheme of an accent.
fn scheme(accent: Accent) -> lapis_ui::ColorScheme {
    looks(&Appearance {
        accent,
        ..Appearance::default()
    })
    .scheme
}

impl Shows for Content {
    fn groups(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let now = parts::now(cx).appearance.clone();
        let theme = now.theme;
        let themes = Item::block("theme", "深色、浅色", move |window, cx| {
            let width = art::card_width(window);
            let choices = [
                Picture::new(Theme::System, "跟随系统", art::both_windows(width, cx)),
                Picture::new(Theme::Light, "浅色", art::window(false, cx)),
                Picture::new(Theme::Dark, "深色", art::window(true, cx)),
            ];
            let set = |settings: &mut Settings, theme| settings.appearance.theme = theme;
            pictures("theme", Framing::Framed, choices, theme, set, window, cx)
        })
        .words("主题 夜间 黑 白 暗色 模式")
        .of([setting!(appearance.theme)]);

        let accent = now.accent;
        let accents = Item::row("accent", "主色", move |window, cx| {
            let choices = Accent::ALL.iter().map(|&accent| {
                let scheme = scheme(accent);
                (accent, scheme.name.into(), art::accent(scheme))
            });
            dots(
                "accent",
                choices,
                accent,
                None,
                |settings, accent| settings.appearance.accent = accent,
                window,
                cx,
            )
        })
        .hint(scheme(accent).name)
        .words("颜色 配色 主题色 强调色")
        .of([setting!(appearance.accent)]);

        let size = Item::row("text-size", "字体大小", move |_, _| {
            segments(
                "text-size",
                &[
                    (TextSize::Small, "小"),
                    (TextSize::Standard, "标准"),
                    (TextSize::Large, "大"),
                    (TextSize::ExtraLarge, "特大"),
                ],
                now.text_size,
                |settings, size| settings.appearance.text_size = size,
            )
        })
        .words("字号 放大")
        .of([setting!(appearance.text_size)]);

        let motion = Item::row("motion", "动画", move |_, _| {
            segments(
                "motion",
                &[
                    (Motion::System, "跟随系统"),
                    (Motion::Full, "完整"),
                    (Motion::Reduced, "减少"),
                ],
                now.motion,
                |settings, motion| settings.appearance.motion = motion,
            )
        })
        .words("动效 过渡 减少动效")
        .of([setting!(appearance.motion)]);

        let sidebar = Item::row("sidebar", "侧栏", |_, _| {
            button("edit-sidebar", "编辑侧栏", |_, cx| {
                close(cx);
                sidebar::edit(cx);
            })
        })
        .hint("选哪些页面留在左边，拖动排顺序")
        .words("导航 钉 固定 歌单 顺序");

        let homes = Item::block("home", "首页", move |window, cx| {
            let covers = art::Covers::get(cx);
            let choices = Home::ALL
                .iter()
                .map(|&home| Picture::new(home, home_name(home), art::home(home, &covers, cx)));
            let choices: Vec<_> = choices.collect();
            let set = |settings: &mut Settings, home| settings.appearance.home = home;
            pictures("home", Framing::Framed, choices, now.home, set, window, cx)
        })
        .words("主页 布局 样式 货架 今天 封面 推荐")
        .of([setting!(appearance.home)]);

        let look = quiet_button("see-home", "打开看看", IconName::House, |_, cx| {
            close(cx);
            navigator::go(Route::Home, cx);
        });
        vec![
            Group::new().item(themes),
            Group::new()
                .item(accents)
                .item(size)
                .item(motion)
                .item(sidebar),
            Group::titled("首页").tools(look).item(homes),
        ]
    }
}

pub fn home_name(home: Home) -> &'static str {
    match home {
        Home::Cover => "封面",
        Home::Today => "今天",
        Home::Shelves => "货架",
    }
}
