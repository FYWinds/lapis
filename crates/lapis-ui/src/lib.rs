//! Design tokens and components of the lapis client.
//!
//! Behaviour (focus, keyboard, pressed and disabled states) comes from
//! `gpui-base`; everything visible is defined here.

mod button;
mod component;
mod cover;
mod experiments;
mod field;
mod icon;
pub mod motion;
mod nav_item;
mod player_bar;
mod segmented;
mod theme;
mod toggle;
mod track_row;
mod window_controls;

pub use button::{Button, ButtonVariant, IconButton};
#[cfg(feature = "devtools")]
pub use component::{ComponentFrame, ComponentTag, TaggedComponent};
pub use component::{ComponentMeta, ComponentUse};
pub use cover::{Badge, BadgeTone, Cover};
pub use experiments::{ActiveExperiments, ExperimentsExt};
pub use field::{SearchField, Slider};
pub use icon::{Assets, Icon, IconName};
pub use nav_item::NavItem;
pub use player_bar::PlayerBar;
pub use segmented::Segmented;
pub use theme::{ActiveTheme, ColorScheme, Theme, set_color_scheme};
pub use toggle::Toggle;
pub use track_row::TrackRow;
pub use window_controls::WindowControls;

/// State types of the controls that keep their value in an entity.
pub use gpui_base::input::InputState;
pub use gpui_base::slider::SliderState;

/// Call once before opening a window.
pub fn init(cx: &mut gpui::App, scheme: ColorScheme) {
    gpui_base::init(cx);
    theme::install(cx, Theme::dark(scheme));
}
