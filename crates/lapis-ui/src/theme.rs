use gpui::{
    App, BoxShadow, Font, FontFallbacks, Global, Hsla, Pixels, black, font, hsla, point, px, rgb,
    white,
};

/// The accent colour of a theme. Everything else follows from the base palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColorScheme {
    /// Stable identifier, for storing the choice.
    pub id: &'static str,
    pub name: &'static str,
    /// `0xRRGGBB`.
    pub accent: u32,
}

impl ColorScheme {
    pub const CORAL: Self = Self {
        id: "coral",
        name: "珊瑚",
        accent: 0xf0556a,
    };
    pub const AZURE: Self = Self {
        id: "azure",
        name: "湖蓝",
        accent: 0x4f8cff,
    };
    pub const VIOLET: Self = Self {
        id: "violet",
        name: "堇紫",
        accent: 0x9b7bff,
    };
    pub const MINT: Self = Self {
        id: "mint",
        name: "薄荷",
        accent: 0x2fbf8f,
    };
    pub const AMBER: Self = Self {
        id: "amber",
        name: "琥珀",
        accent: 0xf0a23b,
    };

    pub const ALL: &[Self] = &[
        Self::CORAL,
        Self::AZURE,
        Self::VIOLET,
        Self::MINT,
        Self::AMBER,
    ];

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|scheme| scheme.id == id)
    }
}

impl Default for ColorScheme {
    fn default() -> Self {
        Self::CORAL
    }
}

/// The design tokens components read. One instance is the active theme.
///
/// Surfaces are opaque and ordered from the window up. Hover, pressed and
/// border colours are translucent white, so they work on every surface.
pub struct Theme {
    pub scheme: ColorScheme,
    font_family: &'static str,
    font_fallbacks: &'static [&'static str],

    /// The window behind the page.
    pub window: Hsla,
    pub sidebar: Hsla,
    /// Cards and grouped content.
    pub raised: Hsla,
    /// What floats above the page: the player bar, popovers, tooltips.
    pub floating: Hsla,
    /// Laid over a surface under the pointer.
    pub hover: Hsla,
    /// Laid over a surface while pressed.
    pub pressed: Hsla,
    pub border: Hsla,
    pub border_strong: Hsla,
    /// Hairline between rows.
    pub divider: Hsla,

    pub text: Hsla,
    pub text_secondary: Hsla,
    pub text_tertiary: Hsla,

    pub accent: Hsla,
    pub accent_hover: Hsla,
    pub accent_pressed: Hsla,
    /// Background of a selected item.
    pub accent_soft: Hsla,
    /// Text and icons on `accent`.
    pub on_accent: Hsla,
    pub danger: Hsla,

    pub radius_xs: Pixels,
    pub radius_sm: Pixels,
    pub radius_md: Pixels,
    pub radius_lg: Pixels,
    pub radius_xl: Pixels,

    pub text_caption: Pixels,
    pub text_small: Pixels,
    pub text_body: Pixels,
    pub text_emphasis: Pixels,
    pub text_title: Pixels,
    pub text_display: Pixels,
}

impl Global for Theme {}

impl Theme {
    pub fn dark(scheme: ColorScheme) -> Self {
        let accent: Hsla = rgb(scheme.accent).into();
        let lightness = |delta: f32| Hsla {
            l: (accent.l + delta).clamp(0., 1.),
            ..accent
        };
        Self {
            scheme,
            font_family: "Segoe UI Variable Text",
            // Noto Sans SC before YaHei: YaHei has no weight between regular
            // and bold, so medium and semibold text would come out bold.
            font_fallbacks: &[
                "Segoe UI",
                "Noto Sans SC",
                "Microsoft YaHei UI",
                "Yu Gothic UI",
                "Malgun Gothic",
            ],

            window: rgb(0x101014).into(),
            sidebar: rgb(0x16161b).into(),
            raised: rgb(0x1c1c22).into(),
            floating: rgb(0x24242c).into(),
            hover: white().opacity(0.06),
            pressed: white().opacity(0.10),
            border: white().opacity(0.08),
            border_strong: white().opacity(0.14),
            divider: white().opacity(0.06),

            text: rgb(0xf3f3f6).into(),
            text_secondary: hsla(240. / 360., 0.06, 0.70, 1.),
            text_tertiary: hsla(240. / 360., 0.05, 0.48, 1.),

            accent,
            accent_hover: lightness(0.06),
            accent_pressed: lightness(-0.06),
            accent_soft: accent.opacity(0.16),
            on_accent: white(),
            danger: rgb(0xe5484d).into(),

            radius_xs: px(4.),
            radius_sm: px(6.),
            radius_md: px(8.),
            radius_lg: px(12.),
            radius_xl: px(18.),

            text_caption: px(11.),
            text_small: px(12.),
            text_body: px(13.),
            text_emphasis: px(15.),
            text_title: px(20.),
            text_display: px(28.),
        }
    }

    /// The interface font with its fallbacks for scripts it lacks.
    pub fn font(&self) -> Font {
        Font {
            fallbacks: Some(FontFallbacks::from_fonts(
                self.font_fallbacks
                    .iter()
                    .map(|name| (*name).to_owned())
                    .collect(),
            )),
            ..font(self.font_family)
        }
    }

    /// Shadow under something that floats above the page.
    pub fn shadow_floating(&self) -> Vec<BoxShadow> {
        vec![
            BoxShadow {
                color: black().opacity(0.45),
                offset: point(px(0.), px(12.)),
                blur_radius: px(32.),
                spread_radius: px(-4.),
                inset: false,
            },
            BoxShadow {
                color: black().opacity(0.30),
                offset: point(px(0.), px(2.)),
                blur_radius: px(6.),
                spread_radius: px(0.),
                inset: false,
            },
        ]
    }

    /// Shadow under a card.
    pub fn shadow_raised(&self) -> Vec<BoxShadow> {
        vec![BoxShadow {
            color: black().opacity(0.28),
            offset: point(px(0.), px(4.)),
            blur_radius: px(14.),
            spread_radius: px(-2.),
            inset: false,
        }]
    }

    /// Glow of an accent-coloured line or dot.
    pub fn glow(&self) -> Vec<BoxShadow> {
        vec![BoxShadow {
            color: self.accent.opacity(0.55),
            offset: point(px(0.), px(0.)),
            blur_radius: px(8.),
            spread_radius: px(0.),
            inset: false,
        }]
    }
}

pub trait ActiveTheme {
    fn theme(&self) -> &Theme;
}

impl ActiveTheme for App {
    fn theme(&self) -> &Theme {
        self.global::<Theme>()
    }
}

/// Switches the colour scheme and redraws every window.
pub fn set_color_scheme(cx: &mut App, scheme: ColorScheme) {
    install(cx, Theme::dark(scheme));
    cx.refresh_windows();
}

pub(crate) fn install(cx: &mut App, theme: Theme) {
    // gpui-base falls back to its own palette for what a component leaves
    // unstyled: the ink, caret and selection of text inputs, and scrollbars.
    let colors = &mut gpui_base::Theme::global_mut(cx).tokens.colors;
    colors.background = theme.window;
    colors.foreground = theme.text;
    colors.muted_foreground = theme.text_tertiary;
    colors.border = theme.border;
    colors.input = theme.border;
    colors.ring = theme.accent;
    colors.selection = theme.accent.opacity(0.35);
    cx.set_global(theme);
}
