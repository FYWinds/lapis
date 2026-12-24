//! Placeholders shown when there are no lyrics to display.

use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, FontWeight, IntoElement, div, prelude::*, px,
};
use lapis_model::{Error, PlayState};
use lapis_ui::{ActiveTheme, Icon, IconName, Levels};

use crate::text::{common, lyrics as text};
use crate::{services::services, words};

/// Why there are no lyrics to follow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lack {
    Missing,
    Instrumental,
}

impl Lack {
    pub fn name(self) -> &'static str {
        match self {
            Self::Missing => text::missing(),
            Self::Instrumental => text::instrumental(),
        }
    }

    pub fn text(self) -> &'static str {
        match self {
            Self::Missing => text::missing_hint(),
            Self::Instrumental => text::instrumental_hint(),
        }
    }

    /// The bars for instrumental tracks only move during playback.
    fn sign(self, size: f32, ink: gpui::Hsla, cx: &App) -> AnyElement {
        match self {
            Self::Missing => Icon::new(IconName::MicVocal)
                .size(px(size))
                .color(ink)
                .into_any_element(),
            Self::Instrumental => {
                let state = &services(cx).playback.read(cx).snapshot().state;
                let plays = *state == PlayState::Playing;
                Levels::three(px(size * 0.8), ink, plays).into_any_element()
            }
        }
    }
}

/// The text column of the view and the vertical position of the current line.
#[derive(Clone, Copy)]
pub(super) struct Place {
    pub left: f32,
    pub width: f32,
    pub align: f32,
    pub em: f32,
    pub anchor: f32,
    pub top: f32,
    pub bottom: f32,
}

impl Place {
    /// Returns a column in place of the lyrics, with the same alignment.
    fn stand(self, top: f32) -> gpui::Div {
        let column = div()
            .absolute()
            .left(px(self.left))
            .w(px(self.width))
            .top(px(top))
            .flex()
            .flex_col();
        match self.align {
            0.75.. => column.items_end().text_right(),
            0.25.. => column.items_center().text_center(),
            _ => column.items_start(),
        }
    }

    fn block(
        self,
        sign: AnyElement,
        name: &'static str,
        text: impl IntoElement,
        action: Option<AnyElement>,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme();
        self.stand((self.top + 8.).max(self.anchor - 24.))
            .gap(px(8.))
            .child(
                div()
                    .size(px(48.))
                    .mb(px(4.))
                    .rounded_full()
                    .bg(theme.ink(0.08))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(sign),
            )
            .child(
                div()
                    .text_size(theme.text_title)
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_height(gpui::relative(1.3))
                    .child(name),
            )
            .child(div().max_w(px(300.)).text_color(theme.ink(0.6)).child(text))
            .children(action.map(|action| div().mt(px(6.)).child(action)))
            .into_any_element()
    }
}

pub(super) fn lacking(place: Place, lack: Lack, cx: &App) -> AnyElement {
    let sign = lack.sign(22., cx.theme().ink(0.7), cx);
    place.block(sign, lack.name(), lack.text(), None, cx)
}

pub(super) fn failure(place: Place, error: &Error, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (hover, pressed) = (theme.ink(0.08), theme.ink(0.13));
    let retry = gpui_base::Button::new("retry-lyrics")
        .h(px(30.))
        .px(px(12.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded_full()
        .border_1()
        .border_color(theme.ink(0.2))
        .text_size(theme.text_small)
        .font_weight(FontWeight::SEMIBOLD)
        .hover(move |style| style.bg(hover))
        .active(move |style| style.bg(pressed))
        .on_click(|_, _, cx| {
            cx.stop_propagation();
            let lyrics = services(cx).lyrics.clone();
            lyrics.update(cx, super::CurrentLyrics::retry);
        })
        .child(
            Icon::new(IconName::RotateCw)
                .size(px(13.))
                .color(theme.text),
        )
        .child(common::retry());
    let sign = Icon::new(IconName::CircleAlert)
        .size(px(22.))
        .color(theme.ink(0.7));
    place.block(
        sign.into_any_element(),
        common::lyrics_not_loaded(),
        words::trouble(error),
        Some(retry.into_any_element()),
        cx,
    )
}

/// Skeleton bars in place of the lines, brightest at the current line.
pub(super) fn pending(place: Place, cx: &App) -> AnyElement {
    const WIDTHS: [f32; 9] = [0.46, 0.62, 0.71, 0.5, 0.66, 0.42, 0.58, 0.68, 0.48];
    const ROUND: Duration = Duration::from_millis(1800);
    let theme = cx.theme();
    let em = place.em;
    let row = em * 1.28 + 2. * (em * 0.3).max(6.) + 4.;
    let bars = (0..12).filter_map(|number| {
        let from = number as f32 - 3.;
        let top = place.anchor + from * row + em * 0.3;
        if top < place.top + em * 0.6 || top + em * 0.74 > place.bottom - em * 0.6 {
            return None;
        }
        let width = (place.width * WIDTHS[number % WIDTHS.len()]).round();
        let left = place.left + (place.width - width) * place.align;
        let ink = if number == 3 {
            0.2
        } else {
            (0.13 - 0.02 * from.abs()).max(0.05)
        };
        let late = number as f32 * 110. / ROUND.as_millis() as f32;
        let breath = Animation::new(ROUND).repeat_synced().with_max_fps(30.);
        let bar = div()
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(width))
            .h(px(em * 0.74))
            .rounded(theme.radius_md)
            .bg(theme.ink(ink))
            .with_animation(("bar", number), breath, move |bar, at| {
                let turn = (at - late) * std::f32::consts::TAU;
                bar.opacity(0.75 - 0.25 * turn.cos())
            });
        Some(bar)
    });
    let caption = place
        .stand((place.top + 6.).max(place.anchor - 3. * row - 20.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(7.))
                .text_size(theme.text_small)
                .text_color(theme.ink(0.55))
                .child(
                    Icon::new(IconName::Clock)
                        .size(px(14.))
                        .color(theme.ink(0.55)),
                )
                .child(common::lyrics_loading()),
        );
    div()
        .absolute()
        .inset_0()
        .child(caption)
        .children(bars)
        .into_any_element()
}

/// A one-line notice for use over a picture or under a cover.
pub fn lack_chip(lack: Lack, cx: &App) -> AnyElement {
    let theme = cx.theme();
    div()
        .max_w_full()
        .h(px(32.))
        .px(px(14.))
        .flex()
        .items_center()
        .gap(px(8.))
        .rounded_full()
        .border_1()
        .border_color(theme.ink(0.1))
        .bg(theme.ink(0.09))
        .text_size(theme.text_small)
        .text_color(theme.ink(0.7))
        .child(lack.sign(15., theme.text, cx))
        .child(
            div()
                .flex_none()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child(lack.name()),
        )
        .child(div().min_w_0().truncate().child(lack.text()))
        .into_any_element()
}

/// A notice with only the name, for places with little room.
pub fn lack_tag(lack: Lack, cx: &App) -> AnyElement {
    let theme = cx.theme();
    div()
        .h(px(28.))
        .px(px(12.))
        .flex()
        .items_center()
        .gap(px(8.))
        .rounded_full()
        .border_1()
        .border_color(theme.ink(0.1))
        .bg(theme.ink(0.09))
        .text_size(theme.text_small)
        .font_weight(FontWeight::SEMIBOLD)
        .child(lack.sign(15., theme.text, cx))
        .child(lack.name())
        .into_any_element()
}

/// The notice as a row in the side panel.
pub fn lack_row(lack: Lack, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let ink = match lack {
        Lack::Missing => theme.text_secondary,
        Lack::Instrumental => theme.accent,
    };
    div()
        .h(px(54.))
        .px(px(14.))
        .flex()
        .items_center()
        .gap(px(12.))
        .rounded(theme.radius_md)
        .bg(theme.ink(0.045))
        .child(div().flex_none().child(lack.sign(15., ink, cx)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text)
                        .child(lack.name()),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(theme.text_small)
                        .text_color(theme.text_tertiary)
                        .child(lack.text()),
                ),
        )
        .into_any_element()
}

/// The notice for the full page, in place of the lyrics.
pub fn lack_stage(lack: Lack, cx: &App) -> AnyElement {
    let theme = cx.theme();
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(14.))
        .gap_y(px(10.))
        .child(
            div()
                .h(px(26.))
                .pl(px(8.))
                .pr(px(10.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded_full()
                .bg(theme.ink(0.1))
                .text_size(theme.text_small)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.ink(0.8))
                .child(lack.sign(15., theme.ink(0.8), cx))
                .child(lack.name()),
        )
        .child(
            div()
                .text_size(theme.text_emphasis)
                .text_color(theme.ink(0.66))
                .child(lack.text()),
        )
        .into_any_element()
}
