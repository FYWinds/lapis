//! The scroll bar of an area at the bottom of a dialog.

use gpui::{App, IntoElement, ScrollHandle, div, prelude::*, size};
use gpui_base::Scrollbar;

use crate::ActiveTheme;

/// A scroll bar that ends above the rounded corner of a dialog. Its parent must
/// be `relative` and as large as the scrolled area.
pub fn short_bar(scroll: &ScrollHandle, cx: &App) -> impl IntoElement + use<> {
    let corner = cx.theme().radius_xl;
    let (seen, hidden) = (scroll.bounds().size, scroll.max_offset().y);
    // Shorter by the same length, so that the thumb still reaches the end.
    let content = size(seen.width, seen.height - corner + hidden);
    let bar = Scrollbar::vertical(scroll)
        .viewport_from_layout()
        .scroll_size(content);
    div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .bottom(corner)
        .child(bar)
}
