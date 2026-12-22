//! The step for what the service is told about what one hears, with a small
//! picture of what comes of it.

use std::time::Duration;

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, Effect, FontWeight, Hsla, IntoElement, ObjectFit,
    Window, div, img, prelude::*, px, rgb, white, with_effect,
};
use gpui_base::transition;
use lapis_ui::{ActiveTheme, Icon, IconName, motion};

use super::{Place, Tour, aside, card, change, choices, now, text, timed, title};
use crate::text::{Say, common, onboarding, onboarding_preview as preview};

/// What else is in the list: its name, whose it is, and when it was heard.
const OTHERS: [[Say; 3]; 5] = [
    [preview::soda, preview::soda_artist, preview::soda_when],
    [preview::eaves, preview::eaves_artist, preview::eaves_when],
    [preview::chime, preview::chime_artist, preview::chime_when],
    [preview::map, preview::map_artist, preview::map_when],
    [
        preview::lighthouse,
        preview::lighthouse_artist,
        preview::lighthouse_when,
    ],
];
const LIST_ROW: f32 = 48.;

impl Tour {
    pub(super) fn record_words(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let reports = now(cx).privacy.report_plays;
        let set = |reports: bool| {
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                change(cx, |settings| settings.privacy.report_plays = reports);
            }
        };
        let yes = choices::line(
            "report",
            onboarding::report(),
            onboarding::report_hint(),
            reports,
            set(true),
            window,
            cx,
        );
        let no = choices::line(
            "keep-quiet",
            onboarding::keep_quiet(),
            onboarding::keep_quiet_hint(),
            !reports,
            set(false),
            window,
            cx,
        );
        vec![
            title(onboarding::record_title(), cx),
            text(onboarding::record_text(), cx),
            div()
                .flex_none()
                .mt(px(18.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(yes)
                .child(no)
                .into_any_element(),
            aside(onboarding::record_aside(), cx),
        ]
    }

    pub(super) fn record_stage(
        &self,
        place: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let reports = now(cx).privacy.report_plays;
        let grows = timed(Duration::from_millis(500), motion::EMPHASIZED_OUT);
        let shows = motion::enter();
        // It gets there a moment after it was sent.
        let sent = motion::paced(Duration::from_millis(260));
        let (grows, shows) = if reports {
            (grows.delay(sent), shows.delay(sent))
        } else {
            (grows, shows)
        };
        let target = if reports { 1. } else { 0. };
        let room = transition("record-room", target, grows, window, cx);
        let shown = transition("record-shown", target, shows, window, cx);

        let theme = cx.theme();
        let (hover, body, track) = (theme.hover, theme.text, theme.track);
        let name = theme.text_of(66.);
        let lapis = card(cx)
            .flex_1()
            // The name of the song has to fit, if only just.
            .min_w(px(93.) + name)
            .max_w(px(220.))
            .pt(px(14.))
            .px(px(16.))
            .pb(px(16.))
            .child(head(IconName::Monitor, "lapis", cx))
            .child(self.playing("", 40., cx).h(px(58.)))
            .child(
                div().h(px(4.)).rounded(px(2.)).bg(track).child(
                    div()
                        .h_full()
                        .w(gpui::relative(0.62))
                        .rounded(px(2.))
                        .bg(body),
                ),
            );
        let new = (room > 0.).then(|| {
            div()
                .flex_none()
                .h(px(LIST_ROW * room))
                .mx(px(-8.))
                .px(px(8.))
                .rounded(px(10.))
                .overflow_hidden()
                .bg(hover)
                .opacity(shown)
                .child(self.playing(preview::song_when(), 34., cx))
        });
        let others = OTHERS.iter().enumerate().map(|(at, song)| {
            let [title, artist, when] = song.map(|text| text());
            self.song(title, artist, at + 2, when, 34., cx)
        });
        let phone = card(cx)
            .w(px(232.))
            .h(px(356.))
            .pt(px(18.))
            .px(px(16.))
            .rounded(px(30.))
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(head(IconName::Smartphone, common::recent_plays(), cx).mb(px(8.)))
            .children(new)
            .children(others);
        div()
            .w_full()
            .max_w(px(place.stage().min(560.)))
            .flex()
            .items_center()
            .justify_center()
            .child(lapis)
            .child(link(reports, window, cx))
            .child(phone)
            .into_any_element()
    }

    /// The song that lapis plays.
    fn playing(&self, when: &'static str, side: f32, cx: &App) -> Div {
        self.song(preview::song(), preview::song_artist(), 0, when, side, cx)
    }

    fn song(
        &self,
        title: &'static str,
        artist: &'static str,
        picture: usize,
        when: &'static str,
        side: f32,
        cx: &App,
    ) -> Div {
        let theme = cx.theme();
        let radius = theme.radius_sm;
        let cover = div().flex_none().size(px(side));
        let cover = match &self.pictures {
            Some(pictures) => cover.child(
                img(pictures.at(picture, 0.))
                    .size_full()
                    .rounded(radius)
                    .object_fit(ObjectFit::Cover),
            ),
            None => cover.rounded(radius).bg(theme.ink(0.07)),
        };
        div()
            .flex_none()
            .h(px(LIST_ROW))
            .flex()
            .items_center()
            .gap(px(10.))
            .child(cover)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(title),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(theme.text_small)
                            .text_color(theme.text_secondary)
                            .child(artist),
                    ),
            )
            .children((!when.is_empty()).then(|| {
                div()
                    .flex_none()
                    .text_size(theme.text_caption)
                    .text_color(theme.text_tertiary)
                    .child(when)
            }))
    }
}

fn head(icon: IconName, name: &'static str, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_size(theme.text_caption)
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.text_tertiary)
        .child(Icon::new(icon).size(px(13.)))
        .child(name)
}

/// The line between the two, whole or broken. It is white in either
/// appearance, because it lies on the stone.
fn link(is_whole: bool, window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
    let whole = transition(
        "record-link",
        if is_whole { 1. } else { 0. },
        motion::fade(),
        window,
        cx,
    );
    let grown = transition(
        "record-mark",
        if is_whole { 1. } else { 0. },
        timed(Duration::from_millis(300), motion::EMPHASIZED_OUT),
        window,
        cx,
    );
    let line = || {
        let dashes = (0..6).map(|_| div().flex_none().w(px(4.)).h_full().bg(white()));
        div()
            .relative()
            .flex_1()
            .h(px(2.))
            .overflow_hidden()
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .gap(px(5.))
                    .opacity(0.35 * (1. - whole))
                    .children(dashes),
            )
            .child(div().absolute().inset_0().bg(white().opacity(0.9 * whole)))
    };
    let mark = |icon: IconName, ground: Hsla, ink: Hsla, there: f32, grown: f32| {
        let mark = div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(ground)
            .child(Icon::new(icon).size(px(17.)).color(ink));
        (there > 0.)
            .then(|| with_effect(mark, Effect::new().opacity(there).scale(0.6 + 0.4 * grown)))
    };
    let ink = rgb(0x1b2a78).into();
    div()
        .flex_none()
        .w(px(88.))
        .flex()
        .items_center()
        .child(line())
        .child(
            div()
                .relative()
                .flex_none()
                .size(px(34.))
                .children(mark(IconName::CloudUpload, white(), ink, whole, grown))
                .children(mark(
                    IconName::CloudOff,
                    white().opacity(0.16),
                    white(),
                    1. - whole,
                    1. - grown,
                )),
        )
        .child(line())
}
