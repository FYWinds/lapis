use gpui::{
    App, FontWeight, Hsla, ImageSource, IntoElement, ObjectFit, Pixels, RenderOnce, SharedString,
    Window, div, hsla, prelude::*, relative,
};
use gpui_base::{AvatarFallback, AvatarImage};

use crate::{ActiveTheme, Appearance, ComponentMeta, ComponentUse, Icon, IconName, component_meta};

static META: ComponentMeta = component_meta!("Avatar");

/// A person's round profile picture. Without an image it shows the first
/// character of their name on a color derived from the name, and without a
/// name a generic figure.
#[derive(IntoElement)]
pub struct Avatar {
    size: Pixels,
    name: Option<SharedString>,
    image: Option<ImageSource>,
    usage: ComponentUse,
}

impl Avatar {
    /// `size` is the diameter. It is designed for 20 to 96 pixels.
    #[track_caller]
    pub fn new(size: Pixels) -> Self {
        Self {
            size,
            name: None,
            image: None,
            usage: ComponentUse::new(&META),
        }
    }

    /// The person's name. Its first character is shown if there is no image.
    pub fn name(mut self, name: impl Into<SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }

    pub fn image(mut self, image: impl Into<ImageSource>) -> Self {
        self.image = Some(image.into());
        self
    }
}

impl RenderOnce for Avatar {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let initial = self
            .name
            .as_deref()
            .and_then(|name| name.trim().chars().next())
            .map(|first| SharedString::from(first.to_uppercase().collect::<String>()));
        let look = match (&self.name, initial) {
            (Some(name), Some(initial)) => {
                let (background, ink) = tint(name, theme.appearance);
                Look {
                    size: self.size,
                    background,
                    ink,
                    initial: Some(initial),
                }
            }
            _ => Look {
                size: self.size,
                background: theme.track,
                ink: theme.text_secondary,
                initial: None,
            },
        };

        let avatar = gpui_base::Avatar::new()
            .flex_none()
            .size(self.size)
            .rounded_full();
        let avatar = match self.image {
            Some(image) => {
                // Shown while the image loads and if loading fails.
                let (loading, failed) = (look.clone(), look);
                avatar
                    // Separates the image from a background of the same color.
                    .border_1()
                    .border_color(theme.border)
                    .image(
                        AvatarImage::new(image)
                            .size_full()
                            .rounded_full()
                            .object_fit(ObjectFit::Cover)
                            .with_loading(move || loading.clone().render().into_any_element())
                            .with_fallback(move || failed.clone().render().into_any_element()),
                    )
            }
            None => avatar.fallback(look.render()),
        };

        let name = self.name;
        self.usage.text(|| name.unwrap_or_default()).tag(avatar)
    }
}

/// The fallback shown instead of the image.
#[derive(Clone)]
struct Look {
    size: Pixels,
    background: Hsla,
    ink: Hsla,
    initial: Option<SharedString>,
}

impl Look {
    fn render(self) -> AvatarFallback {
        AvatarFallback::new()
            .size_full()
            .rounded_full()
            .bg(self.background)
            .flex()
            .items_center()
            .justify_center()
            .text_color(self.ink)
            .child(match self.initial {
                Some(initial) => div()
                    .text_size(self.size * 0.42)
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_height(relative(1.))
                    .child(initial)
                    .into_any_element(),
                None => Icon::new(IconName::User)
                    .size(self.size * 0.5)
                    .color(self.ink)
                    .into_any_element(),
            })
    }
}

/// A soft background and a readable text color, derived from the name.
fn tint(name: &str, appearance: Appearance) -> (Hsla, Hsla) {
    // FNV-1a: stable across runs and platforms, unlike the std hasher.
    let hash = name.chars().fold(0x811c_9dc5_u32, |hash, c| {
        (hash ^ c as u32).wrapping_mul(0x0100_0193)
    });
    let hue = (hash % 360) as f32 / 360.;
    match appearance {
        Appearance::Dark => (hsla(hue, 0.38, 0.27, 1.), hsla(hue, 0.80, 0.84, 1.)),
        Appearance::Light => (hsla(hue, 0.72, 0.90, 1.), hsla(hue, 0.58, 0.32, 1.)),
    }
}
