//! The step for the sound quality of playback and downloads, with the typical
//! size of a song in each quality.

use std::time::Duration;

use gpui::{AnyElement, App, Context, Div, FontWeight, IntoElement, Window, div, prelude::*, px};
use lapis_model::Quality;
use lapis_ui::{ActiveTheme, Icon, IconName, format, tipped};

use super::{Place, Tour, card, now, text, title};
use crate::pages::files::guess_size;
use crate::playing::now::quality_name;
use crate::settings::{download_quality, online_quality, quality_detail};
use crate::text::{common, onboarding, settings_playback};

/// The qualities whose typical file size is known.
const SIZED: [Quality; 7] = [
    Quality::Standard,
    Quality::Higher,
    Quality::ExHigh,
    Quality::Lossless,
    Quality::HiRes,
    Quality::JyEffect,
    Quality::JyMaster,
];
/// Song length assumed for the sizes.
const LENGTH: Duration = Duration::from_secs(240);

impl Tour {
    pub(super) fn quality_words(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let items = [online_quality(cx), download_quality(cx)].map(|item| {
            let control = (item.draw)(window, cx);
            let theme = cx.theme();
            let about = item.hint.clone();
            div()
                .flex_none()
                .min_h(px(58.))
                .px(px(14.))
                .py(px(10.))
                .flex()
                .items_center()
                .gap(px(12.))
                .rounded(theme.radius_lg)
                .bg(theme.ink(0.04))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(item.label))
                        .when(!about.is_empty(), |words| {
                            words.child(
                                div()
                                    .text_size(theme.text_small)
                                    .text_color(theme.text_tertiary)
                                    .child(about),
                            )
                        }),
                )
                .child(control)
        });
        vec![
            title(onboarding::quality(), cx),
            text(onboarding::quality_text(), cx),
            div()
                .flex_none()
                .mt(px(18.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .children(items)
                .into_any_element(),
        ]
    }

    pub(super) fn quality_stage(&self, place: Place, cx: &mut Context<Self>) -> AnyElement {
        let settings = now(cx);
        let (played, kept) = (settings.sound.quality, settings.downloads.quality);
        let theme = cx.theme();
        let head = div()
            .flex()
            .items_baseline()
            .justify_between()
            .px(px(12.))
            .pb(px(10.))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(onboarding::quality_sizes()),
            )
            .child(
                div()
                    .text_size(theme.text_small)
                    .text_color(theme.text_tertiary)
                    .child(onboarding::quality_length()),
            );
        let rows = SIZED.map(|quality| row(quality, quality == played, quality == kept, cx));
        card(cx)
            .w(px(place.stage().min(400.)))
            .pt(px(18.))
            .px(px(12.))
            .pb(px(12.))
            .child(head)
            .children(rows)
            .into_any_element()
    }
}

fn row(quality: Quality, is_played: bool, is_kept: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let is_chosen = is_played || is_kept;
    let sign = |id: &'static str, icon: IconName, tip: &'static str| {
        let icon = Icon::new(icon).size(px(14.)).color(theme.accent);
        tipped((id, quality as usize), tip, icon)
    };
    let played =
        is_played.then(|| sign("played", IconName::Headphones, settings_playback::online()));
    let kept = is_kept.then(|| sign("kept", IconName::Download, common::download()));
    let quiet = |text: gpui::SharedString| {
        div()
            .flex_none()
            .text_size(theme.text_small)
            .text_color(theme.text_tertiary)
            .child(text)
    };
    div()
        .h(px(38.))
        .px(px(12.))
        .flex()
        .items_center()
        .gap(px(8.))
        .rounded(theme.radius_md)
        .when(is_chosen, |row| row.bg(theme.ink(0.05)))
        .child(
            div()
                .when(is_chosen, |name| name.font_weight(FontWeight::SEMIBOLD))
                .child(quality_name(quality)),
        )
        .child(quiet(quality_detail(quality).into()))
        .child(div().flex_1())
        .children(played)
        .children(kept)
        .child(
            div()
                .min_w(px(76.))
                .flex()
                .justify_end()
                .font_features(format::tabular())
                .child(onboarding::quality_about(format::size(guess_size(
                    quality, LENGTH,
                )))),
        )
}
