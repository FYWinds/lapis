use gpui::{
    App, Global, Hsla, IntoElement, Pixels, RenderOnce, Window, WindowControlArea, WindowId, div,
    prelude::*, px, rgb, svg, white,
};

use crate::{ActiveTheme, ComponentMeta, ComponentUse, IconName, component_meta};

static META: ComponentMeta = component_meta!("WindowControls");

/// The minimise, maximise and close buttons of a window that draws its own
/// title bar. The system performs the actions: each button only declares
/// which one it is, which also gives the maximise button its snap layouts.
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
    hover: Hsla,
    hover_ink: Hsla,
}

impl Caption {
    fn render(self, height: Pixels, ink: Hsla) -> impl IntoElement {
        let (hover, hover_ink) = (self.hover, self.hover_ink);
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
            .hover(move |style| style.bg(hover))
            .active(move |style| style.bg(hover.opacity(0.8)))
            // Hides the drag area underneath from the pointer.
            .occlude()
            .window_control_area(self.area)
            .child(
                svg()
                    .path(self.icon.path())
                    .size(px(14.))
                    .text_color(ink)
                    .group_hover(self.name, move |style| style.text_color(hover_ink)),
            )
    }
}

impl RenderOnce for WindowControls {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (ink, hover, text) = (theme.text_secondary, theme.hover, theme.text);
        let caption = |name, area, icon| Caption {
            name,
            area,
            icon,
            hover,
            hover_ink: text,
        };
        let maximize = if window.is_maximized() {
            IconName::Copy
        } else {
            IconName::Square
        };
        let controls = div()
            .flex_none()
            .flex()
            .child(
                caption("window-minimize", WindowControlArea::Min, IconName::Minus)
                    .render(self.height, ink),
            )
            .child(
                caption("window-maximize", WindowControlArea::Max, maximize)
                    .render(self.height, ink),
            )
            .child(
                Caption {
                    hover: rgb(0xe81123).into(),
                    hover_ink: white(),
                    ..caption("window-close", WindowControlArea::Close, IconName::X)
                }
                .render(self.height, ink),
            );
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
