use std::sync::LazyLock;
use std::time::{Duration, Instant};

use gpui::{
    App, BoxShadow, Font, FontFallbacks, Global, Hsla, Pixels, Rgba, Task, Window,
    WindowAppearance, black, font, hsla, point, px, rgb, white,
};

use lapis_text::Script;

use crate::text::theme as text;
use crate::{GlassTheme, LogoPaint, LogoStyle, motion};

/// Noto Sans SC before YaHei: YaHei has no weight between regular and bold, so
/// medium and semibold text would come out bold.
const CHINESE: [&str; 2] = ["Noto Sans SC", "Microsoft YaHei UI"];

/// One that is not installed is passed over.
fn fallbacks(names: impl IntoIterator<Item = &'static str>) -> FontFallbacks {
    FontFallbacks::from_fonts(names.into_iter().map(str::to_owned).collect())
}

/// The Japanese sister of Noto Sans SC first, then the ones that come with
/// Windows. The Chinese ones have the letters all of those lack.
fn japanese(own: [&'static str; 2]) -> FontFallbacks {
    let names = ["Segoe UI", "Noto Sans JP"].into_iter().chain(own);
    fallbacks(names.chain(CHINESE).chain(["Malgun Gothic"]))
}

/// The accent colour of a theme. Everything else follows from the base palette.
#[derive(Debug, Clone, Copy, Eq)]
pub struct ColorScheme {
    /// Stable identifier, for storing the choice.
    pub id: &'static str,
    name: fn() -> &'static str,
    /// `0xRRGGBB`.
    pub accent: u32,
}

impl ColorScheme {
    pub const CORAL: Self = Self {
        id: "coral",
        name: text::coral,
        accent: 0xf0556a,
    };
    pub const ORANGE: Self = Self {
        id: "orange",
        name: text::orange,
        accent: 0xe05a1f,
    };
    pub const AMBER: Self = Self {
        id: "amber",
        name: text::amber,
        accent: 0xb27a12,
    };
    pub const GREEN: Self = Self {
        id: "green",
        name: text::green,
        accent: 0x2c9f6b,
    };
    pub const TEAL: Self = Self {
        id: "teal",
        name: text::teal,
        accent: 0x1b97a6,
    };
    pub const BLUE: Self = Self {
        id: "blue",
        name: text::blue,
        accent: 0x3d82ee,
    };
    pub const VIOLET: Self = Self {
        id: "violet",
        name: text::violet,
        accent: 0x8a6bf0,
    };
    pub const PINK: Self = Self {
        id: "pink",
        name: text::pink,
        accent: 0xdc5a9d,
    };
    pub const GRAPHITE: Self = Self {
        id: "graphite",
        name: text::graphite,
        accent: 0x777b89,
    };

    pub const ALL: &[Self] = &[
        Self::CORAL,
        Self::ORANGE,
        Self::AMBER,
        Self::GREEN,
        Self::TEAL,
        Self::BLUE,
        Self::VIOLET,
        Self::PINK,
        Self::GRAPHITE,
    ];

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|scheme| scheme.id == id)
    }

    pub fn name(self) -> &'static str {
        (self.name)()
    }
}

/// By the identifier: a function has no address of its own to compare.
impl PartialEq for ColorScheme {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Default for ColorScheme {
    fn default() -> Self {
        Self::CORAL
    }
}

/// Whether the interface is light or dark.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Appearance {
    Dark,
    Light,
}

/// What decides the [`Appearance`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AppearanceMode {
    /// Whatever the system is set to, following it when it changes.
    #[default]
    System,
    Dark,
    Light,
}

impl AppearanceMode {
    pub const ALL: &[Self] = &[Self::System, Self::Dark, Self::Light];

    /// Stable identifier, for storing the choice.
    pub fn id(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|mode| mode.id() == id)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::System => text::system(),
            Self::Dark => text::dark(),
            Self::Light => text::light(),
        }
    }

    fn resolve(self, cx: &App) -> Appearance {
        match self {
            Self::Dark => Appearance::Dark,
            Self::Light => Appearance::Light,
            Self::System => match cx.window_appearance() {
                WindowAppearance::Dark | WindowAppearance::VibrantDark => Appearance::Dark,
                WindowAppearance::Light | WindowAppearance::VibrantLight => Appearance::Light,
            },
        }
    }
}

/// What the user chooses about the looks of everything.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Looks {
    pub mode: AppearanceMode,
    pub scheme: ColorScheme,
    /// How many times as large as usual words are.
    pub text_scale: f32,
    /// Whether lists of songs have lower rows, with small covers.
    pub dense_rows: bool,
    pub logo: LogoStyle,
}

impl Default for Looks {
    fn default() -> Self {
        Self {
            mode: AppearanceMode::default(),
            scheme: ColorScheme::default(),
            text_scale: 1.,
            dense_rows: false,
            logo: LogoStyle::default(),
        }
    }
}

impl Looks {
    /// What the logo is drawn with. While the colours of the theme are on
    /// their way, this is where they go.
    pub fn logo(&self) -> LogoPaint {
        let ground = self.logo.ground.unwrap_or(self.scheme.accent);
        LogoPaint::new(self.logo.mark, ground)
    }
}

/// The design tokens components read. One instance is the active theme.
///
/// Surfaces are opaque. Hover, pressed, border and track colours are
/// translucent ink (white on dark, black on light), so they work on every
/// surface and a component need not know which one it sits on.
#[derive(Clone)]
pub struct Theme {
    pub mode: AppearanceMode,
    pub appearance: Appearance,
    pub scheme: ColorScheme,
    /// What the glass surfaces are made of.
    pub glass: GlassTheme,
    /// White on dark, black on light. Laid over anything at low opacity for a
    /// quiet block, see [`Theme::ink`].
    ink: Hsla,
    text_scale: f32,
    pub(crate) dense_rows: bool,
    font_family: &'static str,

    /// The window behind the page.
    pub window: Hsla,
    pub sidebar: Hsla,
    /// Cards and grouped content.
    pub raised: Hsla,
    /// What floats above the page: menus, popovers, dialogs, tooltips.
    pub floating: Hsla,
    /// Laid over a surface under the pointer.
    pub hover: Hsla,
    /// Laid over a surface while pressed.
    pub pressed: Hsla,
    pub border: Hsla,
    pub border_strong: Hsla,
    /// Hairline between rows.
    pub divider: Hsla,
    /// The groove of a switch, a slider or a segmented control.
    pub track: Hsla,
    /// The part of a control that moves in its groove.
    pub thumb: Hsla,
    /// The marker of the chosen option in a segmented control.
    pub marker: Hsla,
    /// Dims the window behind a dialog.
    pub scrim: Hsla,

    pub text: Hsla,
    pub text_secondary: Hsla,
    pub text_tertiary: Hsla,
    /// Secondary text on the large glass surfaces. Firmer than on a page,
    /// because a cover of any brightness may be passing underneath.
    pub text_on_glass: Hsla,

    pub accent: Hsla,
    pub accent_hover: Hsla,
    pub accent_pressed: Hsla,
    /// Background of a selected item.
    pub accent_soft: Hsla,
    /// Text and icons on `accent`.
    pub on_accent: Hsla,
    pub logo_style: LogoStyle,
    /// Behind the mark of the logo, and the mark itself.
    pub logo: Hsla,
    pub on_logo: Hsla,
    pub danger: Hsla,
    pub success: Hsla,
    /// Marks of audio quality.
    pub gold: Hsla,

    pub radius_xs: Pixels,
    pub radius_sm: Pixels,
    pub radius_md: Pixels,
    pub radius_lg: Pixels,
    pub radius_xl: Pixels,
    /// The player bar and what opens over it in the same shape.
    pub radius_bar: Pixels,

    pub text_caption: Pixels,
    pub text_small: Pixels,
    pub text_body: Pixels,
    pub text_emphasis: Pixels,
    /// The heading of a section inside a page.
    pub text_section: Pixels,
    pub text_title: Pixels,
    pub text_display: Pixels,
}

impl Global for Theme {}

impl Theme {
    fn new(looks: Looks, appearance: Appearance) -> Self {
        let Looks {
            mode,
            scheme,
            text_scale,
            dense_rows,
            logo: logo_style,
        } = looks;
        let text = |size: f32| px(size * text_scale);
        let accent: Hsla = rgb(scheme.accent).into();
        let logo = looks.logo();
        // Mixes the accent with white or black; neither has a hue of its own.
        let mixed = |other: f32, amount: f32| Hsla {
            s: accent.s * (1. - amount),
            l: accent.l * (1. - amount) + other * amount,
            ..accent
        };
        let dark = appearance == Appearance::Dark;
        // Ink of the opposite brightness, laid over surfaces at low opacity.
        let ink = if dark { white() } else { black() };
        let pick = |on_dark: u32, on_light: u32| -> Hsla {
            rgb(if dark { on_dark } else { on_light }).into()
        };
        let window = pick(0x101014, 0xf6f6f8);
        Self {
            mode,
            appearance,
            scheme,
            glass: GlassTheme::new(appearance, window),
            ink,
            text_scale,
            dense_rows,
            font_family: "Segoe UI Variable Text",

            window,
            sidebar: pick(0x16161b, 0xececf0),
            raised: pick(0x1c1c22, 0xffffff),
            floating: pick(0x24242c, 0xffffff),
            hover: ink.opacity(if dark { 0.06 } else { 0.05 }),
            pressed: ink.opacity(if dark { 0.10 } else { 0.09 }),
            border: ink.opacity(0.08),
            border_strong: ink.opacity(0.14),
            divider: ink.opacity(0.06),
            track: ink.opacity(if dark { 0.16 } else { 0.12 }),
            thumb: white(),
            marker: if dark { white().opacity(0.14) } else { white() },
            scrim: black().opacity(if dark { 0.5 } else { 0.3 }),

            text: pick(0xf3f3f6, 0x18181c),
            text_secondary: hsla(240. / 360., 0.06, if dark { 0.70 } else { 0.36 }, 1.),
            text_tertiary: hsla(240. / 360., 0.05, if dark { 0.48 } else { 0.56 }, 1.),
            text_on_glass: hsla(240. / 360., 0.06, if dark { 0.80 } else { 0.28 }, 1.),

            accent,
            accent_hover: mixed(1., 0.12),
            accent_pressed: mixed(0., 0.12),
            accent_soft: accent.opacity(0.16),
            on_accent: white(),
            logo_style,
            logo: rgb(logo.ground).into(),
            on_logo: rgb(logo.ink).into(),
            danger: pick(0xe5484d, 0xd13438),
            success: pick(0x3dd68c, 0x18a05f),
            gold: hsla(40. / 360., 0.85, if dark { 0.62 } else { 0.38 }, 1.),

            radius_xs: px(4.),
            radius_sm: px(6.),
            radius_md: px(8.),
            radius_lg: px(12.),
            radius_xl: px(18.),
            radius_bar: px(20.),

            text_caption: text(11.),
            text_small: text(12.),
            text_body: text(13.),
            text_emphasis: text(15.),
            text_section: text(17.),
            text_title: text(20.),
            text_display: text(28.),
        }
    }

    /// For a surface made of a cover, blurred and tinted: what is laid over it
    /// has to be firmer than on a page.
    pub fn on_artwork(&self) -> Self {
        Self {
            hover: self.ink(0.1),
            pressed: self.ink(0.16),
            track: self.ink(0.2),
            text_secondary: self.ink(0.72),
            text_tertiary: self.ink(0.52),
            text_on_glass: self.ink(0.72),
            ..self.clone()
        }
    }

    /// For what stands on a cover itself: white, whatever the interface is.
    pub fn on_picture(&self) -> Self {
        let dark = Self::new(self.looks(), Appearance::Dark);
        Self {
            hover: dark.ink(0.16),
            pressed: dark.ink(0.24),
            track: dark.ink(0.32),
            text: white(),
            text_secondary: dark.ink(0.8),
            text_tertiary: dark.ink(0.72),
            text_on_glass: dark.ink(0.8),
            ..dark
        }
    }

    /// The same font, drawn for large titles.
    pub const DISPLAY: &str = "Segoe UI Variable Display";

    /// The interface font with its fallbacks for scripts it lacks.
    pub fn font(&self) -> Font {
        self.font_for(Script::Usual)
    }

    /// The same for a text in this script. The height of a line and where the
    /// letters stand in it come from the interface font and do not change.
    pub fn font_for(&self, script: Script) -> Font {
        Font {
            fallbacks: Some(Self::fallbacks(script)),
            ..font(self.font_family)
        }
    }

    /// The same for lyrics, which can also stand top to bottom.
    pub fn lyric_font(&self, script: Script) -> Font {
        // The kana of a font for interfaces are narrow. One below the other they
        // would overlap.
        static JAPANESE: LazyLock<FontFallbacks> =
            LazyLock::new(|| japanese(["Yu Gothic", "Meiryo"]));
        match script {
            Script::Usual => self.font(),
            Script::Japanese => Font {
                fallbacks: Some(JAPANESE.clone()),
                ..font(self.font_family)
            },
        }
    }

    /// The fonts for letters that the interface font lacks.
    pub(crate) fn fallbacks(script: Script) -> FontFallbacks {
        static USUAL: LazyLock<FontFallbacks> = LazyLock::new(|| {
            fallbacks(
                ["Segoe UI"]
                    .into_iter()
                    .chain(CHINESE)
                    .chain(["Yu Gothic UI", "Malgun Gothic"]),
            )
        });
        // Yu Gothic itself is too thin for small text.
        static JAPANESE: LazyLock<FontFallbacks> =
            LazyLock::new(|| japanese(["Yu Gothic UI", "Meiryo UI"]));
        match script {
            Script::Usual => USUAL.clone(),
            Script::Japanese => JAPANESE.clone(),
        }
    }

    /// The size of words that no other size is for.
    pub fn text_of(&self, size: f32) -> Pixels {
        px(size * self.text_scale)
    }

    /// How many times as large as usual words are.
    pub fn text_scale(&self) -> f32 {
        self.text_scale
    }

    fn looks(&self) -> Looks {
        Looks {
            mode: self.mode,
            scheme: self.scheme,
            text_scale: self.text_scale,
            dense_rows: self.dense_rows,
            logo: self.logo_style,
        }
    }

    /// On the way from the colours of one theme to those of another.
    fn mix(from: &Self, to: &Self, amount: f32) -> Self {
        let mut mixed = to.clone();
        macro_rules! colors {
            ($($name:ident)*) => {
                $(mixed.$name = mix(from.$name, to.$name, amount);)*
            };
        }
        colors! {
            ink window sidebar raised floating hover pressed border border_strong divider track
            thumb marker scrim text text_secondary text_tertiary text_on_glass accent accent_hover
            accent_pressed accent_soft on_accent logo on_logo danger success gold
        }
        mixed.glass = GlassTheme::mix(&from.glass, &to.glass, amount);
        mixed.glass.window = mixed.window;
        mixed
    }

    /// The same on the ground of the window, for what nothing is to show
    /// through.
    pub fn over_window(&self, strength: f32) -> Hsla {
        self.window.blend(self.ink(strength))
    }

    /// The ink at an opacity: 0.04 to 0.07 for blocks inside a page, which
    /// never use glass.
    pub fn ink(&self, opacity: f32) -> Hsla {
        self.ink.opacity(opacity)
    }

    pub fn is_dark(&self) -> bool {
        self.appearance == Appearance::Dark
    }

    /// Shadows are much fainter on a light surface.
    fn shade(&self, on_dark: f32, on_light: f32) -> Hsla {
        black().opacity(if self.is_dark() { on_dark } else { on_light })
    }

    /// Shadow under something that floats above the page.
    pub fn shadow_floating(&self) -> Vec<BoxShadow> {
        vec![
            BoxShadow {
                color: self.shade(0.50, 0.18),
                offset: point(px(0.), px(12.)),
                blur_radius: px(32.),
                spread_radius: px(-4.),
                inset: false,
            },
            BoxShadow {
                color: self.shade(0.30, 0.10),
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
            color: self.shade(0.30, 0.10),
            offset: point(px(0.), px(4.)),
            blur_radius: px(14.),
            spread_radius: px(-2.),
            inset: false,
        }]
    }

    /// Shadow under the large cover of a page's header.
    pub fn shadow_cover(&self) -> Vec<BoxShadow> {
        vec![
            BoxShadow {
                color: black().opacity(0.55),
                offset: point(px(0.), px(22.)),
                blur_radius: px(44.),
                spread_radius: px(-18.),
                inset: false,
            },
            BoxShadow {
                color: black().opacity(0.18),
                offset: point(px(0.), px(2.)),
                blur_radius: px(8.),
                spread_radius: px(0.),
                inset: false,
            },
        ]
    }

    /// Shadow around a thumb. It has no offset, so the thumb looks centred
    /// in its groove. On light surfaces it is the thumb's only outline, so
    /// it is tighter and darker there.
    pub fn shadow_thumb(&self) -> Vec<BoxShadow> {
        let (opacity, blur, spread) = match self.appearance {
            Appearance::Dark => (0.16, 4., 0.),
            Appearance::Light => (0.30, 3., 0.5),
        };
        vec![BoxShadow {
            color: black().opacity(opacity),
            offset: point(px(0.), px(0.)),
            blur_radius: px(blur),
            spread_radius: px(spread),
            inset: false,
        }]
    }

    /// Shadow under the marker of a chosen option that stands still. On dark
    /// surfaces its colour is enough.
    pub fn shadow_marker(&self) -> Vec<BoxShadow> {
        if self.is_dark() {
            return Vec::new();
        }
        vec![BoxShadow {
            color: black().opacity(0.12),
            offset: point(px(0.), px(1.)),
            blur_radius: px(3.),
            spread_radius: px(0.),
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

/// How long everything takes to get its new colours.
const FADE: Duration = Duration::from_millis(200);

/// The way there. Without a window that is drawn it would not get anywhere, so
/// the task arrives in any case.
struct Fading {
    from: Theme,
    to: Theme,
    since: Instant,
    _arrives: Task<()>,
}

impl Global for Fading {}

/// Switches the colour scheme and redraws every window.
pub fn set_color_scheme(cx: &mut App, scheme: ColorScheme) {
    let looks = cx.theme().looks();
    set_looks(cx, Looks { scheme, ..looks });
}

/// Switches between light, dark and following the system, and redraws every
/// window.
pub fn set_appearance_mode(cx: &mut App, mode: AppearanceMode) {
    let looks = cx.theme().looks();
    set_looks(cx, Looks { mode, ..looks });
}

/// Takes over what the user has chosen, and redraws every window.
pub fn set_looks(cx: &mut App, looks: Looks) {
    if cx.has_global::<Fading>() {
        cx.remove_global::<Fading>();
    }
    install(cx, looks);
    cx.refresh_windows();
}

/// The same, but the colours go over to the new ones.
pub fn fade_to_looks(cx: &mut App, looks: Looks) {
    let from = cx.theme().clone();
    set_looks(cx, looks);
    let to = cx.theme().clone();
    let window = cx.windows().into_iter().next();
    let (Some(window), false) = (window, cx.reduce_motion()) else {
        return;
    };
    let arrives = cx.spawn(async move |cx| {
        let length = motion::paced(FADE) + FADE;
        cx.background_executor().timer(length).await;
        cx.update(|cx| {
            if let Some(fading) = cx.try_global::<Fading>() {
                let to = fading.to.clone();
                cx.remove_global::<Fading>();
                cx.set_global(to);
                cx.refresh_windows();
            }
        });
    });
    cx.set_global(from.clone());
    cx.set_global(Fading {
        from,
        to,
        since: Instant::now(),
        _arrives: arrives,
    });
    let _ = window.update(cx, |_, window, cx| go_on_fading(window, cx));
}

impl Fading {
    /// From 0 to 1.
    fn done(&self) -> f32 {
        let gone = self.since.elapsed().as_secs_f32() / motion::paced(FADE).as_secs_f32();
        let gone = gone.min(1.);
        gone * gone * (3. - 2. * gone)
    }
}

/// While the colours go over to new ones: what they come from, and how far they
/// are from 0 to 1. For colours that are not of the theme.
pub fn fading_from(cx: &App) -> Option<(Appearance, f32)> {
    let fading = cx.try_global::<Fading>()?;
    Some((fading.from.appearance, fading.done()))
}

/// A colour of its own that goes over together with those of the theme.
pub fn on_dark_or_light(dark: Hsla, light: Hsla, cx: &App) -> Hsla {
    let of = |appearance| match appearance {
        Appearance::Dark => dark,
        Appearance::Light => light,
    };
    let now = of(cx.theme().appearance);
    match fading_from(cx) {
        Some((from, done)) => mix(of(from), now, done),
        None => now,
    }
}

fn go_on_fading(window: &mut Window, cx: &mut App) {
    let Some(fading) = cx.try_global::<Fading>() else {
        return;
    };
    let done = fading.done();
    let theme = if done < 1. {
        Theme::mix(&fading.from, &fading.to, done)
    } else {
        fading.to.clone()
    };
    if done < 1. {
        window.on_next_frame(go_on_fading);
    } else {
        cx.remove_global::<Fading>();
    }
    cx.set_global(theme);
    cx.refresh_windows();
}

fn mix(from: Hsla, to: Hsla, amount: f32) -> Hsla {
    let (from, to) = (Rgba::from(from), Rgba::from(to));
    let mix = |from: f32, to: f32| from + (to - from) * amount;
    Rgba {
        r: mix(from.r, to.r),
        g: mix(from.g, to.g),
        b: mix(from.b, to.b),
        a: mix(from.a, to.a),
    }
    .into()
}

/// Call when the system switched between light and dark.
pub fn system_appearance_changed(cx: &mut App) {
    let looks = cx.theme().looks();
    if looks.mode.resolve(cx) != cx.theme().appearance {
        set_looks(cx, looks);
    }
}

pub(crate) fn install(cx: &mut App, looks: Looks) {
    let theme = Theme::new(looks, looks.mode.resolve(cx));
    // gpui-base falls back to its own palette for what a component leaves
    // unstyled: the ink, caret and selection of text inputs, and scrollbars.
    let base = gpui_base::Theme::global_mut(cx);
    base.appearance = match theme.appearance {
        Appearance::Dark => gpui_base::ThemeAppearance::Dark,
        Appearance::Light => gpui_base::ThemeAppearance::Light,
    };
    let colors = &mut base.tokens.colors;
    colors.background = theme.window;
    colors.foreground = theme.text;
    colors.surface = theme.floating;
    colors.surface_foreground = theme.text;
    colors.muted_foreground = theme.text_tertiary;
    colors.border = theme.border;
    colors.input = theme.border;
    colors.ring = theme.accent;
    colors.selection = theme.accent.opacity(0.35);
    cx.set_global(theme);
}
