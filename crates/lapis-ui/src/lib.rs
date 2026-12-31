//! Design tokens and components of the lapis client.
//!
//! Behavior (focus, keyboard, pressed and disabled states) comes from
//! `gpui-base`; everything visible is defined here.

mod ambient;
mod arc_light;
mod avatar;
mod bar_button;
mod button;
mod capsule_button;
mod card;
mod card_grid;
mod carry;
mod chapter_line;
mod chart_card;
mod checkbox;
mod chip;
pub mod clipboard;
pub mod clock;
mod coast;
mod columns;
mod component;
mod cover;
mod dialog;
mod episode_row;
mod experiments;
mod fading;
mod field;
mod find_field;
mod floating;
mod flow;
pub mod focus;
pub mod format;
mod glass;
mod ground;
mod heard_mark;
mod icon;
mod inert;
mod levels;
mod links;
mod list_header;
mod logo;
mod lyric_text;
mod marks;
mod measure;
mod menu;
mod message;
pub mod metrics;
mod miniature;
mod modal;
mod morph;
pub mod motion;
mod nav_item;
mod overlay;
mod page_header;
mod palette;
mod place_card;
mod play_button;
mod play_cover;
mod player_bar;
mod popover;
mod press;
mod progress_bar;
mod progress_line;
mod queue_row;
mod rim;
mod ring;
mod room;
mod rows;
mod scrim;
mod scroll;
mod scrub;
mod section;
mod seek_bar;
mod segmented;
mod select;
mod shelf;
mod side_panel;
mod skeleton;
mod slides;
mod song_row;
mod spinner;
mod swap;
mod tabs;
mod takeover;
mod text;
mod theme;
mod tip;
mod toast;
mod toggle;
mod toned;
mod track;
mod unveil;
mod window_controls;
mod wording;

pub use ambient::{PageTint, Wash};
pub use arc_light::ArcLight;
pub use avatar::Avatar;
pub use bar_button::{BarButton, LikeButton, QualityMark};
pub use button::{Button, ButtonVariant, IconButton, LargeButton};
pub use capsule_button::CapsuleButton;
pub use card::Card;
pub use card_grid::CardGrid;
pub use carry::{Carried, Carry};
pub use chapter_line::{ChapterLine, Part};
pub use chart_card::ChartCard;
pub use checkbox::Checkbox;
pub use chip::Chip;
pub use coast::Coast;
pub use columns::{CardShape, Columns, page_height, page_width};
#[cfg(feature = "devtools")]
pub use component::{ComponentFrame, ComponentTag, TaggedComponent};
pub use component::{ComponentMeta, ComponentUse};
pub use cover::{Badge, BadgeTone, Cover, CoverArt};
pub use dialog::{ConfirmDialog, Dialog};
pub use episode_row::EpisodeRow;
pub use experiments::{ActiveExperiments, ExperimentsExt};
pub use fading::FadingEnd;
pub use field::{SearchField, Slider, TextArea, TextField};
pub use find_field::FindField;
pub use floating::is_open as menu_is_open;
pub use floating::{
    FloatLayer, FloatRegion, FloatRoom, ItemBuilder, TipAnchor, close as close_menu, growing,
    has_suggestions, hide_tip, is_anything_open, offering, on_suggestions_left, open_menu,
    open_suggestions, point_tip, refresh_menu, shrinking,
};
pub use flow::{Flow, FlowStyle};
pub use focus::focus_ring;
pub use glass::{Glass, GlassBody, GlassButton, GlassLight, GlassTheme, GlassTrail, ScrollEdge};
pub use ground::{Ground, Grounded};
pub use heard_mark::HeardMark;
pub use icon::{Assets, Icon, IconName};
pub use inert::{inert, seen};
pub use levels::Levels;
pub use links::LinkText;
pub use list_header::ListHeader;
pub use logo::{Logo, LogoPaint, LogoPicture, LogoStyle, Mark};
pub use lyric_text::{LyricFill, LyricHalo, LyricPlace, LyricStyle, LyricText, TimedWord};
pub use marks::OnDisk;
pub use measure::{at_most, line_width, text_width};
pub use menu::{ContextMenu, DropdownMenu, ItemSwitch, Menu, MenuItem, MenuPanel, MenuTrigger};
pub use message::Message;
pub use miniature::{Miniature, window_size};
pub use morph::{MorphIcon, MorphStyle};
pub use nav_item::NavItem;
pub use overlay::Overlay;
pub use page_header::PageHeader;
pub use palette::{Palette, Rgb, Tone};
pub use place_card::{PlaceCard, PlaceSize};
pub use play_button::PlayButton;
pub use player_bar::{
    BarState, Link, Links, ModeButton, NowPlaying, PlayDisc, PlayerBar, Remark, RemarkLine,
    Trouble, TroubleLine, VolumeButton,
};
pub use popover::{Popover, PopoverHandle};
pub use progress_bar::ProgressBar;
pub use progress_line::ProgressLine;
pub use queue_row::{QueueEntry, QueueRow};
pub use ring::ProgressRing;
pub use room::PageRoom;
pub use rows::{Headings, Rows, RowsRoom};
pub use scrim::Scrim;
pub use scroll::{ListGuide, PageFrame, PageScroll, Place, Rolling, short_bar};
pub use section::Section;
pub use seek_bar::{Progress, SeekBar, SeekEdge, SeekLine};
pub use segmented::Segmented;
pub use select::{Select, SelectOption};
pub use shelf::Shelf;
pub use side_panel::{Mist, PanelEdge, PanelTabs};
pub use skeleton::Skeleton;
pub use slides::Slides;
pub use song_row::{Move, Moved, SongRow};
pub use spinner::Spinner;
pub use swap::{CoverSwap, Swapped, swap, swapped};
pub use tabs::Tabs;
pub use takeover::Takeover;
pub use theme::{
    ActiveTheme, Appearance, AppearanceMode, ColorScheme, Looks, Theme, fade_to_looks, fading_from,
    on_dark_or_light, set_appearance_mode, set_color_scheme, set_looks, system_appearance_changed,
};
pub use tip::{Tipped, tipped};
pub use toast::{ShownToast, Toast, ToastLayer, ToastTone, show_toast, toast};
#[cfg(feature = "devtools")]
pub use toast::{last_toast, toast_titles, toasts};
pub use toggle::Toggle;
pub use toned::{Toned, with_theme};
pub use track::{Cell, Picked, TrackColumn, TrackRow, TrackTable};
pub use unveil::Unveil;
pub use window_controls::{WindowControls, set_title_bar};
pub use wording::{Scripted, Wording};

/// State types of the controls that store their value in an entity.
pub use gpui_base::input::{InputState, TextareaState};
pub use gpui_base::slider::{SliderEvent, SliderState};

/// Call once before opening a window.
pub fn init(cx: &mut gpui::App, looks: Looks) {
    gpui_base::init(cx);
    theme::install(cx, looks);
    focus::init(cx);
    floating::init(cx);
}

/// Call while building a window. Makes centered content exact to the pixel at any
/// scale factor.
pub fn center_exactly(window: &mut gpui::Window) {
    window.set_even_boxes(true);
    window.text_system().set_middle(Some(metrics::MIDDLE));
}

/// Call while building a window that shows the shell. Compiles its shaders in
/// the background, so that the first frame does not wait for them.
pub fn prepare_window(window: &mut gpui::Window, cx: &gpui::App) {
    center_exactly(window);
    ambient::prepare(window, cx);
    flow::prepare(window, cx);
    scrim::prepare(window, cx);
    seek_bar::prepare(window, cx);
    progress_line::prepare(window, cx);
    side_panel::prepare(window, cx);
}
