//! Error message for computers without a usable graphics device.

use std::time::Duration;

use gpui::{AnyWindowHandle, AsyncApp};

use crate::{engine::instance, seams, text::app as text};

/// Time for a graphics driver that is still starting to become available.
const PATIENCE: Duration = Duration::from_secs(5);

/// Shows a system message box if `window` has no graphics device. The window
/// stays empty then and cannot show the error itself.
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
    log::error!("no graphics device available, windows stay empty");
    if !seams::is_in_background() {
        // The message box blocks, so keep it off the main thread.
        blocking::unblock(|| instance::complain(text::no_graphics())).await;
    }
}
