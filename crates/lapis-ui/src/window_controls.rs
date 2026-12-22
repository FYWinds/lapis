use gpui::{
    App, Global, Hsla, IntoElement, Pixels, RenderOnce, Window, WindowControlArea, WindowId, div,
    prelude::*, px,
};

use crate::{ActiveTheme, ComponentMeta, ComponentUse, Icon, IconName, component_meta};

static META: ComponentMeta = component_meta!("WindowControls");

/// The minimise, maximise and close buttons of a window that draws its own
/// title bar. The system performs the actions: each button only declares
/// which one it is, which also gives the maximise button its snap layouts.
///
/// Each takes the full height of the bar, up to the edge of the window, but
/// only its icon answers to the pointer: a fill that tall is too heavy.
#[derive(IntoElement)]
pub struct WindowControls {
    height: Pixels,
    usage: ComponentUse,
}

impl WindowControls {
    /// `height` is that of the title bar, so the icons sit on its centre line.
    #[track_caller]
    pub fn new(height: Pixels) -> Self {
        Self {
            height,
            usage: ComponentUse::new(&META),
        }
    }
}

struct Caption {
    name: &'static str,
    area: WindowControlArea,
    icon: IconName,
    hovered: Hsla,
}

impl Caption {
    fn render(self, height: Pixels, ink: Hsla) -> impl IntoElement {
        // No click handler: consuming the press would cancel the system's action.
        div()
            .id(self.name)
            .group(self.name)
            .flex_none()
            .w(px(46.))
            .h(height)
            .flex()
            .items_center()
            .justify_center()
            // Hides the drag area underneath from the pointer.
            .occlude()
            .window_control_area(self.area)
            .child(
                Icon::new(self.icon)
                    .size(px(14.))
                    .color(ink)
                    .hovered(self.name, self.hovered),
            )
    }
}

impl RenderOnce for WindowControls {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (ink, text, danger) = (theme.text_secondary, theme.text, theme.danger);
        let caption = |name, area, icon, hovered| {
            Caption {
                name,
                area,
                icon,
                hovered,
            }
            .render(self.height, ink)
        };
        let maximize = if window.is_maximized() {
            IconName::WindowRestore
        } else {
            IconName::WindowMaximize
        };
        let controls = div()
            .flex_none()
            .flex()
            .child(caption(
                "window-minimize",
                WindowControlArea::Min,
                IconName::WindowMinimize,
                text,
            ))
            .child(caption(
                "window-maximize",
                WindowControlArea::Max,
                maximize,
                text,
            ))
            .child(caption(
                "window-close",
                WindowControlArea::Close,
                IconName::WindowClose,
                danger,
            ));
        self.usage.tag(controls)
    }
}

/// The window that draws its own title bar, and how tall the bar is.
struct OwnTitleBar {
    window: WindowId,
    height: Pixels,
}

impl Global for OwnTitleBar {}

/// Call from a window that draws its own title bar. What covers the whole
/// window, such as the scrim of a dialog, then keeps the bar usable: the
/// window can still be moved, minimised and closed.
pub fn set_title_bar(window: &Window, height: Pixels, cx: &mut App) {
    cx.set_global(OwnTitleBar {
        window: window.window_handle().window_id(),
        height,
    });
}

/// The drag area and the window buttons again, to lay over a layer that
/// covers the title bar. Nothing for a window with the system's title bar.
pub(crate) fn title_bar_overlay(window: &Window, cx: &App) -> Option<impl IntoElement + use<>> {
    let (drag, controls) = title_bar_parts(window, cx)?;
    Some(
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .child(drag)
            .child(div().absolute().top_0().right_0().child(controls)),
    )
}

/// The same apart from each other, for a layer that has something of its own
/// in the title bar: the drag area belongs under that.
pub(crate) fn title_bar_parts(
    window: &Window,
    cx: &App,
) -> Option<(impl IntoElement + use<>, WindowControls)> {
    let bar = cx.try_global::<OwnTitleBar>()?;
    (bar.window == window.window_handle().window_id()).then(|| {
        let drag = div()
            .id("title-bar-drag")
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(bar.height)
            .window_control_area(WindowControlArea::Drag);
        (drag, WindowControls::new(bar.height))
    })
}
