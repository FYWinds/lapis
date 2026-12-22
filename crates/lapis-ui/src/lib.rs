//! Design tokens and components of the lapis client.
//!
//! Behaviour (focus, keyboard, pressed and disabled states) comes from
//! `gpui-base`; everything visible is defined here.

mod ambient;
mod avatar;
mod button;
mod checkbox;
mod component;
mod cover;
mod dialog;
mod experiments;
mod field;
mod floating;
pub mod format;
mod glass;
mod icon;
mod levels;
mod menu;
mod message;
pub mod metrics;
mod morph;
pub mod motion;
mod nav_item;
mod page_header;
mod palette;
mod player_bar;
mod popover;
mod rim;
mod rows;
mod scroll;
mod segmented;
mod select;
mod skeleton;
mod tabs;
mod theme;
mod toast;
mod toggle;
mod track_row;
mod window_controls;

pub use ambient::Wash;
pub use avatar::Avatar;
pub use button::{Button, ButtonVariant, IconButton};
pub use checkbox::Checkbox;
#[cfg(feature = "devtools")]
pub use component::{ComponentFrame, ComponentTag, TaggedComponent};
pub use component::{ComponentMeta, ComponentUse};
pub use cover::{Badge, BadgeTone, Cover, CoverArt};
pub use dialog::{ConfirmDialog, Dialog};
pub use experiments::{ActiveExperiments, ExperimentsExt};
pub use field::{SearchField, Slider};
pub use floating::{FloatLayer, FloatRegion};
pub use glass::{Glass, GlassBody, GlassButton, GlassTheme, ScrollEdge};
pub use icon::{Assets, Icon, IconName};
pub use levels::Levels;
pub use menu::{ContextMenu, DropdownMenu, Menu, MenuItem, MenuPanel, MenuTrigger};
pub use message::Message;
pub use morph::{MorphIcon, MorphStyle};
pub use nav_item::NavItem;
pub use page_header::PageHeader;
pub use palette::{Palette, Rgb, Tone};
pub use player_bar::{ModeButton, NowPlaying, PlayerBar, QualityMark, VolumeButton};
pub use popover::{Popover, PopoverHandle};
pub use scroll::{ListGuide, PageFrame, PageScroll, Place};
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
pub use track_row::{TrackColumn, TrackRow, TrackTable};
pub use window_controls::{WindowControls, set_title_bar};

/// State types of the controls that keep their value in an entity.
pub use gpui_base::input::InputState;
pub use gpui_base::slider::{SliderEvent, SliderState};

/// Call once before opening a window.
pub fn init(cx: &mut gpui::App, mode: AppearanceMode, scheme: ColorScheme) {
    gpui_base::init(cx);
    theme::install(cx, mode, scheme);
}

/// Call while building a window that shows the shell: compiles its shaders in
/// the background, so the first frame does not wait for them.
pub fn prepare_window(window: &gpui::Window, cx: &gpui::App) {
    ambient::prepare(window, cx);
    rim::prepare(window, cx);
}
