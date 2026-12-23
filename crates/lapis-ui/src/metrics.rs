//! The distances the shell and every page agree on, in logical pixels.

use gpui::{Pixels, Window};

/// Height of the strip along the top of the window that holds the capsules and
/// the window buttons, and that moves the window when dragged.
pub const TOP_BAR: f32 = 60.;
/// Height of the glass capsules in the top bar.
pub const CAPSULE: f32 = 36.;
/// Distance of floating glass from the window's edges and from each other.
pub const FLOAT_GAP: f32 = 8.;
/// Width of the sidebar's glass.
pub const SIDEBAR: f32 = 212.;
/// Where a page's area begins: past the sidebar.
pub const PAGE_LEFT: f32 = FLOAT_GAP + SIDEBAR;
/// Height of the player bar's glass.
pub const PLAYER_BAR: f32 = 64.;
/// How much of the window's bottom the player bar takes, its gap included.
pub const BAR_ROOM: f32 = PLAYER_BAR + FLOAT_GAP;
/// From a page's left edge to its content. Lists stand [`LIST_OUTSET`]
/// further out, so the text inside their rows lines up with it.
pub const GUTTER: f32 = 28.;
pub const LIST_OUTSET: f32 = 8.;
/// Between two sections of a page.
pub const SECTION_GAP: f32 = 30.;
/// A window narrower than this has no room for a wide search field next to a
/// collapsed page title.
pub const NARROW: f32 = 1100.;
/// A window lower than this gets tighter rows in the sidebar.
pub const LOW: f32 = 700.;

/// The distance to the edges for what lies in the middle of something else and
/// is placed by numbers. Worked out from the sizes both are drawn in: rounded by
/// itself it would be off by a pixel at some scales.
pub fn centering(around: Pixels, inner: Pixels, window: &Window) -> Pixels {
    (window.box_length(around) - window.box_length(inner)) / 2.
}

/// How far above its baseline the middle of a line of text is, in ems. Digits and
/// capitals have theirs at 0.35, and Chinese characters at 0.37: between them
/// neither is off by a whole pixel.
pub const MIDDLE: f32 = 0.355;
