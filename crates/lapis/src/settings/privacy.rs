//! What the service is told, and what this machine remembers.

use gpui::{App, Context, IntoElement, Task, Window, div, prelude::*, px};
use lapis_store::PastSearch;
use lapis_ui::{ActiveTheme, Icon, IconName, Toast, ToastTone, Toggle, toast};

use super::item::{Group, Item, setting};
use super::parts::{self, button, switch, value};
use super::{Question, Shows, ask};
use crate::engine::Change;
use crate::services::{change_account, services};
use crate::words;

pub struct Content {
    /// `None` until they are read.
    searches: Option<Vec<PastSearch>>,
    reading: Task<()>,
}

impl Content {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let library = services(cx).library.clone();
        // Everybody has their own.
        cx.observe(&library, |this, _, cx| this.read(cx)).detach();
        Self {
            searches: None,
            reading: Task::ready(()),
        }
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        let searches = services(cx).engine.profile().searches();
        self.reading = cx.spawn(async move |this, cx| {
            let searches = searches.await;
            let _ = this.update(cx, |this, cx| {
                match searches {
                    Ok(searches) => this.searches = Some(searches),
                    Err(error) => log::warn!("nobody knows what was searched for: {error}"),
                }
                cx.notify();
            });
        });
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        let Some(before) = self.searches.take().filter(|it| !it.is_empty()) else {
            return;
        };
        self.searches = Some(Vec::new());
        cx.notify();
        let profile = services(cx).engine.profile();
        let cleared = profile.clear_searches();
        self.reading = cx.spawn(async move |this, cx| {
            let cleared = cleared.await;
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = cleared {
                    let failed = Toast::new("没能清空").description(words::trouble(&error));
                    toast(cx, failed.tone(ToastTone::Error));
                    return this.read(cx);
                }
                let this = cx.weak_entity();
                let undone = Toast::new("已清空搜索历史").icon(IconName::Trash).action(
                    "撤销",
                    move |_, cx| {
                        let restored = profile.restore_searches(before.clone());
                        let _ = this.update(cx, |this, cx| this.restore(restored, cx));
                    },
                );
                toast(cx, undone);
            });
        });
    }

    fn restore(&mut self, restored: lapis_store::Reply<()>, cx: &mut Context<Self>) {
        self.reading = cx.spawn(async move |this, cx| {
            let restored = restored.await;
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = restored {
                    let failed = Toast::new("没能撤销").description(words::trouble(&error));
                    toast(cx, failed.tone(ToastTone::Error));
                }
                this.read(cx);
            });
        });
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

        let count = self.searches.as_ref().map(Vec::len);
        let this = cx.weak_entity();
        let searches = Item::row("searches", "搜索历史", move |_, cx| match count {
            None => div().into_any_element(),
            Some(0) => value("已经清空", cx).into_any_element(),
            Some(_) => button("clear-searches", "清空", move |_, cx| {
                let _ = this.update(cx, |this, cx| this.clear(cx));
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

    fn entered(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.read(cx);
    }
}
