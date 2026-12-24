//! What is sent to the service, and what is stored on this machine.

use gpui::{App, Context, IntoElement, Window, div, prelude::*, px};
use lapis_ui::{ActiveTheme, Icon, IconName, Toggle};

use super::Shows;
use super::item::{Group, Item, setting};
use super::parts::{self, button, value};
use crate::app::session;
use crate::desktop::discord;
use crate::dialogs::{Question, ask};
use crate::engine::Change;
use crate::search::History;
use crate::services::services;
use crate::text::{common, settings_privacy as text};

pub struct Content;

impl Content {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let history = services(cx).searches.clone();
        cx.observe(&history, |_, _, cx| cx.notify()).detach();
        Self
    }
}

/// Switches between the random device identity and the user's own. This ends the
/// session, so a signed-in user has to confirm it first.
fn switch_device(random: bool, cx: &mut App) {
    let switch = move |cx: &mut App| session::change(Change::RandomDevice(random), cx);
    if services(cx).engine.account().is_none() {
        return switch(cx);
    }
    let question = Question {
        title: if random {
            text::device_ask_random()
        } else {
            text::device_ask_own()
        }
        .into(),
        text: text::device_ask_text().into(),
        yes: text::device_ask_yes().into(),
        is_danger: false,
        then: std::rc::Rc::new(move |cx| switch(cx)),
    };
    ask(question, cx);
}

/// A switch that is always off and disabled.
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
                .child(text::telemetry_off()),
        )
        .child(Toggle::new("telemetry", false).disabled(true))
}

impl Shows for Content {
    fn groups(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let now = parts::now(cx).privacy.clone();
        let reports = Item::switch(
            "report-plays",
            text::report(),
            setting!(privacy.report_plays),
        )
        .hint(if now.report_plays {
            text::report_hint_on()
        } else {
            text::report_hint_off()
        })
        .words(text::report_words());
        let discord = discord::is_there(cx).then(|| {
            Item::switch(
                "discord",
                text::discord(),
                setting!(privacy.show_in_discord),
            )
            .hint(text::discord_hint())
            .words(text::discord_words())
        });
        let telemetry = Item::row("telemetry", text::telemetry(), |_, cx| never(cx))
            .hint(text::telemetry_hint())
            .words(text::telemetry_words());
        let device = Item::row("random-device", text::device(), move |_, _| {
            Toggle::new("random-device", now.random_device)
                .on_change(|random, _, cx| switch_device(random, cx))
        })
        .hint(text::device_hint())
        .words(text::device_words())
        .of(setting!(privacy.random_device))
        .undo(|_, cx| switch_device(false, cx));

        let history = services(cx).searches.clone();
        let count = history.read(cx).past().map(<[_]>::len);
        let searches = Item::row("searches", text::history(), move |_, cx| match count {
            None => div().into_any_element(),
            Some(0) => value(text::history_none(), cx).into_any_element(),
            Some(_) => button("clear-searches", common::clear(), move |_, cx| {
                history.update(cx, History::clear);
            })
            .into_any_element(),
        })
        .hint(match count {
            None | Some(0) => String::new(),
            Some(count) => text::history_hint(count),
        })
        .words(text::history_words());
        let mut told = Group::new().item(reports);
        told.items.extend(discord);
        vec![
            told.item(telemetry).item(device),
            Group::new().item(searches),
        ]
    }
}
