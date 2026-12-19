//! Design tokens and components of the lapis client.
//!
//! Behaviour (focus, keyboard, pressed and disabled states) comes from
//! `gpui-base`; everything visible is defined here.

mod button;
mod component;
mod experiments;
mod nav_item;
mod theme;
mod toggle;
mod track_row;

pub use button::{Button, ButtonVariant};
#[cfg(feature = "devtools")]
pub use component::{ComponentFrame, ComponentTag, TaggedComponent};
pub use component::{ComponentMeta, ComponentUse};
pub use experiments::{ActiveExperiments, ExperimentsExt};
pub use nav_item::NavItem;
pub use theme::{ActiveTheme, Theme};
pub use toggle::Toggle;
pub use track_row::TrackRow;

/// Call once before opening a window.
pub fn init(cx: &mut gpui::App) {
    gpui_base::init(cx);
    let theme = Theme::dark();
    // gpui-base falls back to its own palette for what a component leaves
    // unstyled: the ink, caret and selection of text inputs, and scrollbars.
    let colors = &mut gpui_base::Theme::global_mut(cx).tokens.colors;
    colors.background = theme.background;
    colors.foreground = theme.text;
    colors.muted_foreground = theme.text_muted;
    colors.border = theme.border;
    colors.input = theme.border;
    colors.ring = theme.accent;
    colors.selection = theme.accent.opacity(0.35);
    cx.set_global(theme);
}
