//! Colours, sizes, motion, and which of the home pages.

use gpui::{Context, Window};
use lapis_store::settings::{Accent, Appearance, Home, Motion, SongRows, TextSize, Theme};
use lapis_ui::IconName;

use super::item::{Group, Item, setting};
use super::parts::{self, Framing, Picture, button, dots, pictures, quiet_button};
use super::{Shows, art, close};
use crate::app::looks;
use crate::shell::route::Route;
use crate::shell::{navigator, sidebar};
use crate::text::{common, settings_look as text};

pub struct Content;

impl Content {
    pub fn new(_: &mut Window, _: &mut Context<Self>) -> Self {
        Self
    }
}

/// The colour scheme of an accent.
fn scheme(accent: Accent) -> lapis_ui::ColorScheme {
    looks::of(&Appearance {
        accent,
        ..Appearance::default()
    })
    .scheme
}

impl Shows for Content {
    fn groups(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let now = parts::now(cx).appearance.clone();
        let themes = Item::block("theme", text::theme(), move |window, cx| {
            let width = art::card_width(window);
            let choices = [
                Picture::new(
                    Theme::System,
                    common::follow_system(),
                    art::both_windows(width, cx),
                ),
                Picture::new(Theme::Light, text::theme_light(), art::window(false, cx)),
                Picture::new(Theme::Dark, text::theme_dark(), art::window(true, cx)),
            ];
            let field = setting!(appearance.theme);
            pictures("theme", Framing::Framed, choices, field, window, cx)
        })
        .words(text::theme_words())
        .of(setting!(appearance.theme));

        let accent = now.accent;
        let accents = Item::row("accent", text::accent(), move |window, cx| {
            let choices = Accent::ALL.iter().map(|&accent| {
                let scheme = scheme(accent);
                (accent, scheme.name.into(), art::accent(scheme))
            });
            dots(
                "accent",
                choices,
                setting!(appearance.accent),
                None,
                window,
                cx,
            )
        })
        .hint(scheme(accent).name)
        .words(text::accent_words())
        .of(setting!(appearance.accent));

        let size = Item::segments(
            "text-size",
            text::text_size(),
            setting!(appearance.text_size),
            &[
                (TextSize::Small, text::text_size_small()),
                (TextSize::Standard, text::text_size_standard()),
                (TextSize::Large, text::text_size_large()),
                (TextSize::ExtraLarge, text::text_size_extra_large()),
            ],
        )
        .words(text::text_size_words());

        let rows = Item::segments(
            "song-rows",
            text::song_rows(),
            setting!(appearance.song_rows),
            &[
                (SongRows::Comfortable, text::song_rows_comfortable()),
                (SongRows::Compact, text::song_rows_compact()),
            ],
        )
        .hint(text::song_rows_hint())
        .words(text::song_rows_words());

        let motion = Item::segments(
            "motion",
            text::motion(),
            setting!(appearance.motion),
            &[
                (Motion::System, common::follow_system()),
                (Motion::Full, text::motion_full()),
                (Motion::Reduced, text::motion_reduced()),
            ],
        )
        .words(text::motion_words());

        let sidebar = Item::row("sidebar", text::sidebar(), |_, _| {
            button("edit-sidebar", text::sidebar_edit(), |_, cx| {
                close(cx);
                sidebar::edit(cx);
            })
        })
        .hint(text::sidebar_hint())
        .words(text::sidebar_words());

        let homes = Item::block("home", text::home(), move |window, cx| {
            let covers = art::Covers::get(cx);
            let choices = Home::ALL
                .iter()
                .map(|&home| Picture::new(home, home_name(home), art::home(home, &covers, cx)));
            let choices: Vec<_> = choices.collect();
            let field = setting!(appearance.home);
            pictures("home", Framing::Framed, choices, field, window, cx)
        })
        .words(text::home_words())
        .of(setting!(appearance.home));

        let look = quiet_button("see-home", text::home_see(), IconName::House, |_, cx| {
            close(cx);
            navigator::go(Route::Home, cx);
        });
        vec![
            Group::new().item(themes),
            Group::new()
                .item(accents)
                .item(size)
                .item(rows)
                .item(motion)
                .item(sidebar),
            Group::titled(text::home()).tools(look).item(homes),
        ]
    }
}

pub fn home_name(home: Home) -> &'static str {
    match home {
        Home::Cover => text::home_cover(),
        Home::Today => text::home_today(),
        Home::Shelves => text::home_shelves(),
    }
}
