//! The step for the appearance: the theme, the home page and the style of the
//! now playing page. The theme applies to the whole window; the pages are shown
//! in the preview next to the choices.

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, FontWeight, IntoElement, Window, div, prelude::*, px,
};
use lapis_store::settings::{Home, PageStyle, Theme};
use lapis_ui::{ActiveTheme, Segmented};

use super::choices::Card;
use super::preview::{self, View};
use super::{Place, Tour, change, choices, now, title};
use crate::settings::{home_name, style_name};
use crate::text::{Say, common, onboarding};

const THEMES: [(Theme, Say); 3] = [
    (Theme::System, common::follow_system),
    (Theme::Dark, common::dark),
    (Theme::Light, common::light),
];
/// Gap between two cards.
const GAP: f32 = 12.;

impl Tour {
    pub(super) fn look_words(
        &mut self,
        place: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let settings = now(cx);
        let (theme, home, style) = (
            settings.appearance.theme,
            settings.appearance.home,
            settings.now_playing.style,
        );
        let width = (place.words - 2. * GAP) / 3.;
        let label = |text: &'static str| {
            let theme = cx.theme();
            div()
                .flex_none()
                .text_size(theme.text_small)
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_secondary)
                .child(text)
        };
        let group = |name: &'static str| label(name).mt(px(16.)).mb(px(8.));
        let (homes, styles) = (group(common::home()), group(onboarding::player()));
        // A low window has no room for theme cards. The names are enough, since
        // the whole window shows the theme.
        let themes = if place.is_low() {
            let chosen = THEMES.iter().position(|it| it.0 == theme);
            let names = Segmented::new("theme", chosen.unwrap_or(0))
                .snug()
                .items(THEMES.map(|it| it.1()))
                .on_change(|index, _, cx| set_theme(THEMES[index].0, cx));
            div()
                .flex_none()
                .mt(px(6.))
                .flex()
                .items_center()
                .justify_between()
                .child(label(onboarding::theme()))
                .child(names)
        } else {
            let label = group(onboarding::theme());
            let cards = THEMES.map(|(value, name)| {
                choices::picture(
                    Card {
                        id: ("theme", value as usize),
                        name: name(),
                        width,
                        is_chosen: value == theme,
                    },
                    choices::theme(value, width, cx),
                    move |_: &ClickEvent, _, cx| set_theme(value, cx),
                    window,
                    cx,
                )
            });
            div().flex_none().child(label).child(row(cards))
        };
        let home_cards: Vec<_> = Home::ALL
            .iter()
            .map(|&value| {
                choices::picture(
                    Card {
                        id: ("home", value as usize),
                        name: home_name(value),
                        width,
                        is_chosen: value == home,
                    },
                    choices::home(value, cx),
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        change(cx, |settings| settings.appearance.home = value);
                        this.look_at(View::Home, cx);
                    }),
                    window,
                    cx,
                )
            })
            .collect();
        let style_cards: Vec<_> = PageStyle::ALL
            .iter()
            .map(|&value| {
                choices::picture(
                    Card {
                        id: ("style", value as usize),
                        name: style_name(value),
                        width,
                        is_chosen: value == style,
                    },
                    choices::page(value, cx),
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        change(cx, |settings| settings.now_playing.style = value);
                        this.look_at(View::Player, cx);
                    }),
                    window,
                    cx,
                )
            })
            .collect();
        vec![
            title(onboarding::look(), cx),
            themes.into_any_element(),
            homes.into_any_element(),
            row(home_cards).into_any_element(),
            styles.into_any_element(),
            row(style_cards).into_any_element(),
        ]
    }

    fn look_at(&mut self, view: View, cx: &mut Context<Self>) {
        if let Some(preview) = &mut self.preview {
            preview.show(view, cx);
        }
    }

    pub(super) fn look_stage(&self, place: Place, cx: &App) -> AnyElement {
        // As wide as possible without getting too high for the window.
        let width = place.stage().min(1.18 * place.height);
        preview::frame(width, self.preview.as_ref(), cx)
    }
}

fn row(cards: impl IntoIterator<Item = impl IntoElement>) -> Div {
    div().flex_none().flex().gap(px(GAP)).children(cards)
}

fn set_theme(theme: Theme, cx: &mut App) {
    change(cx, |settings| settings.appearance.theme = theme);
}
