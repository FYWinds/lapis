//! Starting on a computer that has nothing to draw with.

use std::time::Duration;

use gpui::{AnyWindowHandle, AsyncApp};

use crate::{engine::instance, seams, text::app as text};

/// A driver that is only just starting is there after this.
const PATIENCE: Duration = Duration::from_secs(5);

/// Says why `window` stays empty, if it does. It cannot say so itself.
pub async fn complain_if_missing(window: AnyWindowHandle, cx: &mut AsyncApp) {
    let is_missing = |cx: &mut AsyncApp| {
        let specs = window.update(cx, |_, window, _| window.gpu_specs());
        specs.is_ok_and(|specs| specs.is_none())
    };
    if !is_missing(cx) {
        return;
    }
    cx.background_executor().timer(PATIENCE).await;
    if !is_missing(cx) {
        return;
    }
    log::error!("there is still nothing to draw with, the windows stay empty");
    if !seams::is_in_background() {
        // Everything else goes on meanwhile.
        blocking::unblock(|| instance::complain(text::no_graphics())).await;
    }
}
