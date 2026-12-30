//! Layout sizes shared by the shell and all pages, in logical pixels.

use gpui::{Pixels, Window};

/// Height of the strip along the top of the window. It holds the capsules and
/// the window buttons, and moves the window when dragged.
pub const TOP_BAR: f32 = 60.;
/// Height of the glass capsules in the top bar.
pub const CAPSULE: f32 = 36.;
/// Distance of floating glass from the window's edges and from each other.
pub const FLOAT_GAP: f32 = 8.;
/// Width of the sidebar's glass.
pub const SIDEBAR: f32 = 212.;
/// Left edge of the page area, next to the sidebar.
pub const PAGE_LEFT: f32 = FLOAT_GAP + SIDEBAR;
/// Height of the player bar's glass.
pub const PLAYER_BAR: f32 = 64.;
/// Space the player bar takes up at the bottom of the window, with its gap.
pub const BAR_ROOM: f32 = PLAYER_BAR + FLOAT_GAP;
/// Height of the bar with the actions for several selected rows.
pub const BATCH_BAR: f32 = 44.;
/// Space that bar takes up at the end of a page, with its gap.
pub const BATCH_ROOM: f32 = BATCH_BAR + FLOAT_GAP;
/// From a page's left edge to its content. Lists extend [`LIST_OUTSET`]
/// further out, so the text inside their rows lines up with it.
pub const GUTTER: f32 = 28.;
pub const LIST_OUTSET: f32 = 8.;
/// Space between two sections of a page.
pub const SECTION_GAP: f32 = 30.;
/// A window narrower than this has no room for a wide search field next to a
/// collapsed page title.
pub const NARROW: f32 = 1100.;
/// Windows shorter than this get tighter rows in the sidebar.
pub const LOW: f32 = 700.;

/// Offset that centers `inner` within `around` when it is positioned manually.
/// Calculated from the sizes both are drawn in, because rounding the offset
/// separately would be off by a pixel at some scales.
pub fn centering(around: Pixels, inner: Pixels, window: &Window) -> Pixels {
    (window.box_length(around) - window.box_length(inner)) / 2.
}

/// Height of the middle of a line of text above its baseline, in ems. It is
/// 0.35 for digits and capitals and 0.37 for Chinese characters; with a value
/// in between, neither is off by a whole pixel.
pub const MIDDLE: f32 = 0.355;
