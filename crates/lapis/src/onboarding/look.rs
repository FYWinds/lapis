//! The step for the looks: the colours, which home page, which page of the
//! current song. The colours change on the whole window; the pages show in the
//! preview beside the choices.

use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, IntoElement, Window, div, prelude::*, px,
};
use lapis_store::settings::{Home, PageStyle, Theme};
use lapis_ui::{ActiveTheme, Segmented};

use super::choices::Card;
use super::preview::View;
use super::{Message, Place, Tour, change, choices, now, title};
use crate::settings::{home_name, style_name};
use crate::text::{common, onboarding};

const THEMES: [(Theme, Message); 3] = [
    (Theme::System, common::follow_system),
    (Theme::Dark, onboarding::dark),
    (Theme::Light, onboarding::light),
];
/// Between two cards.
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
        // The whole window shows it anyway.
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
                        this.preview.view = View::Home;
                        cx.notify();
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
                        this.preview.view = View::Player;
                        cx.notify();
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

    pub(super) fn look_stage(
        &mut self,
        place: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let settings = now(cx);
        // As wide as there is room, and never higher than fits.
        let width = place.stage().min(1.18 * place.height);
        self.preview.draw(
            settings.appearance.home,
            settings.now_playing.style,
            width,
            self.pictures.as_ref(),
            window,
            cx,
        )
    }
}

fn row(cards: impl IntoIterator<Item = impl IntoElement>) -> Div {
    div().flex_none().flex().gap(px(GAP)).children(cards)
}

fn set_theme(theme: Theme, cx: &mut gpui::App) {
    change(cx, |settings| settings.appearance.theme = theme);
}
