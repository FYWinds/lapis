//! What stands over a page besides the bars that are always there. The shell
//! says how much its panel takes, the pages keep out of the way, and so does
//! everything that floats at the bottom.

use gpui::{App, Global, Pixels};

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PageRoom {
    /// What the page gives up at its right side to a panel beside it.
    pub right: Pixels,
    /// How much of its right side lies under a panel instead, in a window too
    /// narrow to share.
    pub covered: Pixels,
    /// The bar for several rows is out, at the bottom of the page.
    pub batch: bool,
}

impl Global for PageRoom {}

impl PageRoom {
    pub fn get(cx: &App) -> Self {
        cx.try_global().copied().unwrap_or_default()
    }

    /// Everything is drawn again if that changes something. It may be called
    /// for every frame of a panel on its way.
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
