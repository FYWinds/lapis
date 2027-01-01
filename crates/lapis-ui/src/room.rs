//! Space on a page that is taken up by something other than the bars that are
//! always there. The shell sets the width of its panel; the pages and
//! everything that floats at the bottom adjust to it.

use gpui::{App, Global, Pixels};

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PageRoom {
    /// Width that a panel beside the page takes from its right side.
    pub right: Pixels,
    /// Width of the page that a panel covers on the right instead, in a window
    /// too narrow for both.
    pub covered: Pixels,
    /// Whether the bar for several selected rows is shown at the bottom.
    pub batch: bool,
    /// Height above the player bar taken up by the lyric island while it is
    /// shown, including a gap. Everything else that floats there is above it.
    pub island: Pixels,
    /// Additional space at the end of a page, so that its last row can be
    /// scrolled clear of the island.
    pub foot: Pixels,
}

impl Global for PageRoom {}

impl PageRoom {
    pub fn get(cx: &App) -> Self {
        cx.try_global().copied().unwrap_or_default()
    }

    /// Sets how much width a panel takes, without redrawing anything. This changes
    /// in every frame while the panel opens, so the shell calls it before it draws
    /// the parts that depend on it.
    pub fn set_side(cx: &mut App, right: Pixels, covered: Pixels) {
        let room = Self::get(cx);
        cx.set_global(Self {
            right,
            covered,
            ..room
        });
    }

    /// Redraws all windows, but only if the value changes.
    pub fn update(cx: &mut App, change: impl FnOnce(&mut Self)) {
        let before = Self::get(cx);
        let mut room = before;
        change(&mut room);
        if room != before {
            cx.set_global(room);
            cx.refresh_windows();
        }
    }
}
