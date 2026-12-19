use gpui::{App, Global, Hsla, Pixels, px, rgb};

/// The design tokens components read. One instance is the active theme.
pub struct Theme {
    pub name: &'static str,
    pub font_family: &'static str,

    pub background: Hsla,
    pub sidebar: Hsla,
    pub surface: Hsla,
    pub surface_hover: Hsla,
    pub surface_active: Hsla,
    pub border: Hsla,
    pub text: Hsla,
    pub text_muted: Hsla,
    pub accent: Hsla,
    pub accent_hover: Hsla,
    pub accent_text: Hsla,
    pub danger: Hsla,

    pub radius_small: Pixels,
    pub radius_medium: Pixels,
    pub text_small: Pixels,
    pub text_body: Pixels,
    pub text_title: Pixels,
}

impl Global for Theme {}

impl Theme {
    pub fn dark() -> Self {
        Self {
            name: "dark",
            font_family: "Microsoft YaHei UI",
            background: rgb(0x111214).into(),
            sidebar: rgb(0x17181b).into(),
            surface: rgb(0x1e2024).into(),
            surface_hover: rgb(0x282b30).into(),
            surface_active: rgb(0x31353b).into(),
            border: rgb(0x2c2f35).into(),
            text: rgb(0xe6e7ea).into(),
            text_muted: rgb(0x8b9099).into(),
            accent: rgb(0x4f8cff).into(),
            accent_hover: rgb(0x6a9dff).into(),
            accent_text: rgb(0xffffff).into(),
            danger: rgb(0xe5484d).into(),
            radius_small: px(4.),
            radius_medium: px(8.),
            text_small: px(12.),
            text_body: px(14.),
            text_title: px(22.),
        }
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
