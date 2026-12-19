//! Design tokens and components of the lapis client.
//!
//! Behaviour (focus, keyboard, pressed and disabled states) comes from
//! `gpui-base`; everything visible is defined here.

mod avatar;
mod button;
mod checkbox;
mod component;
mod cover;
mod dialog;
mod experiments;
mod field;
mod icon;
mod menu;
pub mod motion;
mod nav_item;
mod player_bar;
mod popover;
mod segmented;
mod select;
mod skeleton;
mod tabs;
mod theme;
mod toast;
mod toggle;
mod track_row;
mod window_controls;

pub use avatar::Avatar;
pub use button::{Button, ButtonVariant, IconButton};
pub use checkbox::Checkbox;
#[cfg(feature = "devtools")]
pub use component::{ComponentFrame, ComponentTag, TaggedComponent};
pub use component::{ComponentMeta, ComponentUse};
pub use cover::{Badge, BadgeTone, Cover};
pub use dialog::{ConfirmDialog, Dialog};
pub use experiments::{ActiveExperiments, ExperimentsExt};
pub use field::{SearchField, Slider};
pub use icon::{Assets, Icon, IconName};
pub use menu::{
    ContextMenu, DropdownMenu, Menu, MenuItem, MenuLayer, MenuPanel, MenuTrigger, PanelAlign,
};
pub use nav_item::NavItem;
pub use player_bar::{PlayerBar, Repeat};
pub use popover::{Popover, PopoverHandle};
pub use segmented::Segmented;
pub use select::{Select, SelectOption};
pub use skeleton::Skeleton;
pub use tabs::Tabs;
pub use theme::{
    ActiveTheme, Appearance, AppearanceMode, ColorScheme, Theme, set_appearance_mode,
    set_color_scheme, system_appearance_changed,
};
pub use toast::{Toast, ToastLayer, ToastTone, toast};
pub use toggle::Toggle;
pub use track_row::TrackRow;
pub use window_controls::{WindowControls, set_title_bar};

/// State types of the controls that keep their value in an entity.
pub use gpui_base::input::InputState;
pub use gpui_base::slider::{SliderEvent, SliderState};

/// Call once before opening a window.
pub fn init(cx: &mut gpui::App, mode: AppearanceMode, scheme: ColorScheme) {
    gpui_base::init(cx);
    theme::install(cx, mode, scheme);
}
