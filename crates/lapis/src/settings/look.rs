//! Appearance: colors, the logo, sizes, the home page, the player page and
//! animations.

use gpui::{
    App, Context, Div, Entity, FontWeight, SharedString, Window, div, prelude::*, px, relative,
};
use lapis_store::settings::{
    Accent, AppIcon, Appearance, Backdrop, Home, IconColor, ModeAnimation, Motion, PageStyle,
    SongRows, TextSize, Theme,
};
use lapis_ui::{ActiveTheme, ColorScheme, IconName, Logo, MorphIcon, Select, SelectOption};

use super::color_picker::{ColorEvent, ColorPicker};
use super::item::{Group, Item, setting};
use super::parts::{self, Framing, Picture, button, dots, pictures, quiet_button};
use super::{Shows, art, close};
use crate::app::{looks, scale};
use crate::player::{self, Door};
use crate::playing::controls;
use crate::playing::playback::Turned;
use crate::services::services;
use crate::shell::route::Route;
use crate::shell::{navigator, sidebar};
use crate::text::{Say, common, settings_look as text};

const ANIMATIONS: [(ModeAnimation, Say); 3] = [
    (ModeAnimation::Replace, text::mode_animation_replace),
    (ModeAnimation::Blur, text::mode_animation_blur),
    (ModeAnimation::Draw, text::mode_animation_draw),
];
const MODES: [IconName; 4] = [
    IconName::Repeat,
    IconName::RepeatOne,
    IconName::Shuffle,
    IconName::ListOrdered,
];

pub struct Content {
    /// For the custom color of the logo.
    picker: Entity<ColorPicker>,
    /// How many times the sample icon of each animation has changed.
    turns: [usize; ANIMATIONS.len()],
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
        let playback = services(cx).playback.clone();
        // The previews of the player page show the cover of the current track.
        cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify())
            .detach();
        Self {
            picker,
            turns: [0; ANIMATIONS.len()],
        }
    }
}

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
            Group::new().item(size).item(whole_scale(cx)).item(rows),
            Group::titled(text::home_and_sidebar())
                .tools(look)
                .item(homes)
                .item(sidebar),
            self.player(cx),
            Group::titled(text::animations())
                .item(motion)
                .item(self.modes(cx)),
        ]
    }
}

impl Content {
    fn player(&self, cx: &App) -> Group {
        let style = parts::now(cx).now_playing.style;
        let styles = Item::block("page-style", text::page_style(), move |window, cx| {
            let choices = PageStyle::ALL
                .iter()
                .map(|&style| Picture::new(style, style_name(style), art::page(style, cx)));
            let choices: Vec<_> = choices.collect();
            let field = setting!(now_playing.style);
            pictures("page-style", Framing::Framed, choices, field, window, cx)
        })
        .words(text::page_style_words())
        .of(setting!(now_playing.style));
        let look = quiet_button(
            "see-page",
            text::page_style_see(),
            IconName::Maximize,
            |_, cx| {
                if services(cx).playback.read(cx).track().is_some() {
                    close(cx);
                    player::open(Door::Bar, cx);
                }
            },
        )
        .disabled(services(cx).playback.read(cx).track().is_none());

        let backdrops = Item::segments(
            "page-backdrop",
            text::backdrop(),
            setting!(now_playing.backdrop),
            &[
                (Backdrop::Clouds, text::backdrop_clouds()),
                (Backdrop::Mesh, text::backdrop_mesh()),
            ],
        )
        .hint(text::backdrop_hint())
        .dim(style != PageStyle::Lyrics)
        .words(text::backdrop_words());

        Group::titled(text::player())
            .tools(look)
            .item(styles)
            .item(backdrops)
    }

    /// The animation of the play mode button.
    fn modes(&self, cx: &mut Context<Self>) -> Item {
        let animation = parts::now(cx).now_playing.mode_animation;
        let (turns, this) = (self.turns, cx.weak_entity());
        Item::block(
            "mode-animation",
            text::mode_animation(),
            move |window, cx| {
                let turn = move |index: usize, cx: &mut App| {
                    let _ = this.update(cx, |this, cx| {
                        this.turns[index] += 1;
                        cx.notify();
                    });
                };
                let theme = cx.theme();
                let (back, color) = (theme.ink(0.04), theme.text);
                let choices: Vec<_> = ANIMATIONS
                    .iter()
                    .enumerate()
                    .map(|(index, (animation, name))| {
                        let icon = MODES[turns[index] % MODES.len()];
                        let icon = MorphIcon::new(("mode-sample", index), icon, px(26.), color)
                            .style(controls::morph(*animation));
                        let art = div()
                            .h(px(72.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(back)
                            .child(icon);
                        let turn = turn.clone();
                        Picture::new(*animation, name(), art).on_enter(move |_, cx| turn(index, cx))
                    })
                    .collect();
                let act = move |chosen: ModeAnimation, _: &mut Window, cx: &mut App| {
                    if let Some(at) = ANIMATIONS.iter().position(|it| it.0 == chosen) {
                        turn(at, cx);
                    }
                    parts::change(cx, |settings| settings.now_playing.mode_animation = chosen);
                };
                let pictures = parts::pictures_that(
                    "mode-animation",
                    Framing::Framed,
                    choices,
                    animation,
                    act,
                    window,
                    cx,
                );
                labeled(text::mode_animation(), "", pictures, cx)
            },
        )
        .words(text::mode_animation_words())
        .of(setting!(now_playing.mode_animation))
    }
}

/// Adds the label and the hint of a block above its pictures.
fn labeled(label: &'static str, hint: &'static str, pictures: impl IntoElement, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .child(div().font_weight(FontWeight::MEDIUM).child(label))
        .when(!hint.is_empty(), |block| {
            let hint = div()
                .mt(px(2.))
                .line_height(relative(1.45))
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .child(hint);
            block.child(hint)
        })
        .child(div().mt(px(10.)).child(pictures))
}

/// Shows the scale that is in use, because the chosen one may be too large for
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

/// The symbol in the app logo.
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
        labeled(text::icon(), text::icon_hint(), pictures, cx)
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

pub fn style_name(style: PageStyle) -> &'static str {
    match style {
        PageStyle::Split => text::page_style_split(),
        PageStyle::Lyrics => text::page_style_lyrics(),
        PageStyle::Cover => text::page_style_cover(),
    }
}
