//! Reports the state of the desktop lyrics to scripts.

use gpui::App;

use super::Shared;

/// Window and strip positions are in physical pixels.
pub fn report(cx: &App) -> String {
    let Some(Shared(desk)) = cx.try_global() else {
        return String::new();
    };
    let desk = desk.read(cx);
    let rect = |it: windows::Win32::Foundation::RECT| {
        format!("{},{},{},{}", it.left, it.top, it.right, it.bottom)
    };
    let strip = desk.tools.part(desk.tools.strip, 1.);
    let taskbar = super::taskbar::shared(cx);
    let taskbar = taskbar.map_or_else(String::new, |it| it.read(cx).report());
    format!(
        "{taskbar}\ndesk open={} visible={} covered={} shown={:?} text={} real={} tools={} strip={} part={} \
         panel={:?} size={} scale={} places={:?}",
        desk.windows.is_some(),
        desk.is_visible,
        desk.is_covered,
        desk.shown(),
        rect(desk.text),
        (desk.windows.as_ref()).map_or_else(String::new, |it| rect(it.text_handle.rect())),
        rect(desk.tools.window),
        rect(strip),
        desk.part.map(rect).unwrap_or_default(),
        desk.panel,
        desk.look.size,
        desk.scale,
        desk.places,
    )
}
