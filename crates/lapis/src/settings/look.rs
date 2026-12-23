//! Colours, the logo, sizes, motion, and which of the home pages.

use gpui::{App, Context, Entity, FontWeight, SharedString, Window, div, prelude::*, px, relative};
use lapis_store::settings::{
    Accent, AppIcon, Appearance, Home, IconColor, Motion, SongRows, TextSize, Theme,
};
use lapis_ui::{ActiveTheme, ColorScheme, IconName, Logo, Select, SelectOption};

use super::color_picker::{ColorEvent, ColorPicker};
use super::item::{Group, Item, setting};
use super::parts::{self, Framing, Picture, button, dots, pictures, quiet_button};
use super::{Shows, art, close};
use crate::app::{looks, scale};
use crate::services::services;
use crate::shell::route::Route;
use crate::shell::{navigator, sidebar};
use crate::text::{common, settings_look as text};

pub struct Content {
    /// For the user's own colour of the logo.
    picker: Entity<ColorPicker>,
}

impl Content {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let color = parts::now(cx).appearance.icon_custom;
        let picker = cx.new(|cx| ColorPicker::new(color, window, cx));
        cx.subscribe(&picker, |_, _, event, cx| match *event {
            ColorEvent::Tried(color) => looks::try_logo(color, cx),
            ColorEvent::Chosen(color) => {
                parts::change(cx, |settings| settings.appearance.icon_custom = color);
            }
        })
        .detach();
        let settings = services(cx).settings.clone();
        cx.observe_in(&settings, window, |this, settings, window, cx| {
            let color = settings.read(cx).appearance.icon_custom;
            this.picker
                .update(cx, |picker, cx| picker.show(color, window, cx));
        })
        .detach();
        Self { picker }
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
                Picture::new(Theme::Light, common::light(), art::window(false, cx)),
                Picture::new(Theme::Dark, common::dark(), art::window(true, cx)),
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
                (accent, scheme.name().into(), art::accent(scheme))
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
        .hint(scheme(accent).name())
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
            button("edit-sidebar", common::edit_sidebar(), |_, cx| {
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
        let mut colours = Group::new().item(accents).item(icons()).item(icon_color());
        if now.icon_color == IconColor::Custom {
            let picker = self.picker.clone();
            let picker = Item::block("icon-custom", "", move |_, _| picker).silent();
            colours = colours.item(picker);
        }
        vec![
            Group::new().item(themes),
            colours,
            Group::new()
                .item(size)
                .item(whole_scale(cx))
                .item(rows)
                .item(motion)
                .item(sidebar),
            Group::titled(text::home()).tools(look).item(homes),
        ]
    }
}

/// Shows the scale that is in use. The one that was chosen may be too large for
/// the screen.
fn whole_scale(cx: &App) -> Item {
    let now = scale::now(cx);
    let steps = scale::STEPS.into_iter().filter(|step| *step <= now.most);
    let steps: Vec<_> = steps.collect();
    let hint: SharedString = if now.is_limited() {
        text::scale_limited(now.most).into()
    } else {
        text::scale_hint().into()
    };
    Item::row("scale", text::scale(), move |_, _| {
        let chosen = steps.iter().position(|step| *step == now.percent);
        let options: Vec<_> = steps
            .iter()
            .map(|step| SelectOption::new(format!("{step}%")))
            .collect();
        Select::new("scale", chosen.unwrap_or(usize::MAX))
            .width(px(100.))
            .options(options)
            .on_change(move |index, _, cx| {
                parts::change(cx, |settings| settings.appearance.scale = steps[index]);
            })
    })
    .hint(hint)
    .words(text::scale_words())
    .of(setting!(appearance.scale))
}

/// What the logo of the program shows.
fn icons() -> Item {
    let choices = AppIcon::ALL.iter().map(|&icon| {
        let name = match icon {
            AppIcon::Repeat => text::icon_repeat(),
            AppIcon::BassClef => text::icon_bass_clef(),
            AppIcon::Flat => text::icon_flat(),
            AppIcon::Rest => text::icon_rest(),
        };
        let art = div()
            .flex()
            .justify_center()
            .child(Logo::new(px(52.)).mark(looks::mark(icon)));
        Picture::new(icon, name, art)
    });
    Item::block("app-icon", text::icon(), move |window, cx| {
        let field = setting!(appearance.icon);
        let pictures = pictures("app-icon", Framing::Bare, choices, field, window, cx);
        let theme = cx.theme();
        let hint = div()
            .line_height(relative(1.45))
            .text_size(theme.text_small)
            .text_color(theme.text_tertiary)
            .child(text::icon_hint());
        div()
            .child(div().font_weight(FontWeight::MEDIUM).child(text::icon()))
            .child(hint.mt(px(2.)).mb(px(10.)))
            .child(pictures)
    })
    .hint(text::icon_hint())
    .words(text::icon_words())
    .of(setting!(appearance.icon))
}

fn icon_color() -> Item {
    Item::segments(
        "icon-color",
        text::icon_color(),
        setting!(appearance.icon_color),
        &[
            (IconColor::Accent, text::icon_color_accent()),
            (IconColor::Coral, ColorScheme::CORAL.name()),
            (IconColor::Custom, text::icon_color_custom()),
        ],
    )
    .words(text::icon_color_words())
    .of(setting!(appearance.icon_custom))
}

pub fn home_name(home: Home) -> &'static str {
    match home {
        Home::Cover => text::home_cover(),
        Home::Today => text::home_today(),
        Home::Shelves => text::home_shelves(),
    }
}
