//! What the service is told, and what this machine remembers.

use gpui::{App, Context, IntoElement, Window, div, prelude::*, px};
use lapis_ui::{ActiveTheme, Icon, IconName, Toggle};

use super::item::{Group, Item, setting};
use super::parts::{self, button, switch, value};
use super::{Question, Shows, ask};
use crate::engine::Change;
use crate::search::History;
use crate::services::{change_account, services};

pub struct Content;

impl Content {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let history = services(cx).searches.clone();
        cx.observe(&history, |_, _, cx| cx.notify()).detach();
        Self
    }
}

/// Goes on as the other device. That ends the session, so whoever is signed in
/// has a say first.
fn switch_device(random: bool, cx: &mut App) {
    let switch = move |cx: &mut App| change_account(Change::RandomDevice(random), cx);
    if services(cx).engine.account().is_none() {
        return switch(cx);
    }
    let question = Question {
        title: if random {
            "改用随机的设备标识？"
        } else {
            "改回这台电脑的设备标识？"
        }
        .into(),
        text: "切换后会退出登录，要重新扫码登录。下载的歌和设置不受影响。".into(),
        yes: "切换并退出登录".into(),
        is_danger: false,
        then: std::rc::Rc::new(move |_, cx| switch(cx)),
    };
    ask(question, cx);
}

/// A switch that nobody can move.
fn never(cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .child(
                    Icon::new(IconName::Lock)
                        .size(px(13.))
                        .color(theme.text_tertiary),
                )
                .child("一直关闭"),
        )
        .child(Toggle::new("telemetry", false).disabled(true))
}

impl Shows for Content {
    fn groups(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let now = parts::now(cx).privacy.clone();
        let reports = Item::row("report-plays", "上报播放记录", move |_, _| {
            switch("report-plays", now.report_plays, |settings, on| {
                settings.privacy.report_plays = on;
            })
        })
        .hint(if now.report_plays {
            "你在这里听的歌会记进账号的最近播放"
        } else {
            "在这里听的歌不会进账号的最近播放"
        })
        .words("历史 听歌 隐私 上传")
        .of([setting!(privacy.report_plays)]);
        let telemetry = Item::row("telemetry", "使用数据和日志", |_, cx| never(cx))
            .hint("lapis 没有做这类上报，所以打不开")
            .words("遥测 统计 埋点 上传 崩溃");
        let device = Item::row("random-device", "随机的设备标识", move |_, _| {
            Toggle::new("random-device", now.random_device)
                .on_change(|random, _, cx| switch_device(random, cx))
        })
        .hint("登录时不用这台电脑的硬件信息。切换会退出登录，要重新扫码")
        .words("设备 ID 指纹 硬件")
        .of([setting!(privacy.random_device)])
        .undo(|_, cx| switch_device(false, cx));

        let history = services(cx).searches.clone();
        let count = history.read(cx).past().map(<[_]>::len);
        let searches = Item::row("searches", "搜索历史", move |_, cx| match count {
            None => div().into_any_element(),
            Some(0) => value("已经清空", cx).into_any_element(),
            Some(_) => button("clear-searches", "清空", move |_, cx| {
                history.update(cx, History::clear);
            })
            .into_any_element(),
        })
        .hint(match count {
            None | Some(0) => String::new(),
            Some(count) => format!("这台电脑上有 {count} 条"),
        })
        .words("记录 清除");
        vec![
            Group::new().item(reports).item(telemetry).item(device),
            Group::new().item(searches),
        ]
    }
}
